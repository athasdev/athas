#!/usr/bin/env python3
"""Check or fetch reviewed, single-file GitHub skills at their manifest's pinned commit."""

import argparse
import json
import re
from pathlib import Path
from subprocess import check_output

OFFICIAL = Path(__file__).resolve().parent.parent / "extensions" / "official"
TREE = re.compile(r"https://github\.com/([\w.-]+/[\w.-]+)/tree/([0-9a-f]{40})/([\w./-]+)")
FILES = ("SKILL.md", "LICENSE.txt")


def fetch(url: str) -> bytes:
    data = check_output(["curl", "-q", "-fsS", "--max-time", "20", "--max-filesize", "262144", url])
    if not data.strip() or len(data) > 256 * 1024 or data.lstrip().startswith(b"<"):
        raise ValueError(f"Invalid skill asset at {url}")
    data.decode("utf-8")
    return data


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true", help="replace local Markdown and license after fetching both")
    parser.add_argument("folders", nargs="*", help="skill-* folder names (default: all pinned skills)")
    args = parser.parse_args()
    pending = {}
    for name in args.folders:
        if not re.fullmatch(r"skill-[a-z0-9_-]+", name):
            parser.error(f"Invalid folder: {name}")
    folders = [OFFICIAL / name for name in args.folders] or sorted(OFFICIAL.glob("skill-*"))
    for folder in folders:
        if folder.is_symlink():
            parser.error(f"Refusing to sync symlink {folder}")
        manifest = json.loads((folder / "extension.json").read_text())
        url = manifest.get("repository", {}).get("url", "")
        if not args.folders and "/tree/" not in url:
            continue
        match = TREE.fullmatch(url)
        if not match or any(part in ("", ".", "..") for part in match[3].split("/")):
            parser.error(f"{folder.name}: expected https://github.com/OWNER/REPO/tree/FULL_COMMIT_SHA/DIRECTORY")
        base = f"https://raw.githubusercontent.com/{match[1]}/{match[2]}/{match[3]}"
        for name in FILES:
            target = folder / name
            data = fetch(f"{base}/{name}")
            if target.is_symlink():
                parser.error(f"Refusing to replace symlink {target}")
            if not target.is_file() or target.read_bytes() != data:
                pending[target] = data
                print(f"Changed: {folder.name}/{name}")
        print(f"Checked {folder.name} at {match[2]}")
    if args.write:
        for target, data in pending.items():
            target.write_bytes(data)
    return int(bool(pending) and not args.write)


if __name__ == "__main__":
    raise SystemExit(main())
