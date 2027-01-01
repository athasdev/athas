#!/usr/bin/env python3
"""Stage Athas registry files locally. --all rebuilds both indexes from official manifests.
A partial run replaces only the named entries. Package archives are deployed separately.
"""

import argparse
import json
import shutil
from pathlib import Path

from generate_extensions_catalog import official_entries

CDN_BASE_URL = "https://athas.dev/extensions"


def index_entry(manifest: dict, path: str, has_icon: bool) -> dict:
    """What the website lists (`mapRegistryEntry`): the manifest, flattened."""
    category = manifest["categories"][0]
    # A category the website does not know is listed there under Languages, so a new one goes into
    # its `normalizeCategory` first. "AI" is what the local models' manifests say.
    categories = {"AI": "Models", "Agent": "Agents", "Sandbox": "Sandboxes", "Integration": "Apps", "Language": "Languages",
                  "Skill": "Skills", "Theme": "Themes"}
    entry = {
        "id": manifest["id"],
        "name": manifest.get("displayName", manifest["name"]),
        "description": manifest.get("description", ""),
        "version": manifest["version"],
        "category": "MCP" if path.startswith("mcp/") else categories[category],
        "manifestUrl": f"{CDN_BASE_URL}/{path}/extension.json",
        "distribution": "marketplace",
    }
    if has_icon:
        entry["icon"] = f"{CDN_BASE_URL}/{path}/icon.svg"
    return entry


def publish(folder: Path, path: str, manifest: dict, out: Path, manifests: dict, index: list) -> str:
    (out / path).mkdir(parents=True, exist_ok=True)
    (out / path / "extension.json").write_text(json.dumps(manifest, indent=1, ensure_ascii=False) + "\n")
    if "Skill" in manifest["categories"]:
        for filename in ("SKILL.md", "LICENSE.txt"):
            if (folder / filename).is_file():
                shutil.copyfile(folder / filename, out / path / filename)
    for old, entry in list(manifests.items()):
        if old != path and entry.get("id") == manifest["id"]:
            del manifests[old]
    manifests[path] = manifest
    icon = folder / "icon.svg"
    if icon.exists():
        shutil.copyfile(icon, out / path / "icon.svg")
    entry = index_entry(manifest, path, icon.exists())
    for position, listed in enumerate(index):
        if listed.get("id") == entry["id"]:
            index[position] = entry
            break
    else:
        index.append(entry)
    return path


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", required=True, help="the registry folder to write into")
    parser.add_argument("--previous-index", type=Path, help="retain built-in appearance entries and listing metadata on a full deployment")
    scope = parser.add_mutually_exclusive_group()
    scope.add_argument("--skills", action="store_true", help="publish only the official skill folders")
    scope.add_argument("--all", action="store_true", help="publish every official extension")
    parser.add_argument("folders", nargs="*", help="the folders under extensions/official to publish")
    args = parser.parse_args()

    out = Path(args.out).expanduser().resolve()
    if args.folders and (args.all or args.skills):
        parser.error("choose either a scope or explicit folder names")
    entries = list(official_entries())
    if args.skills:
        entries = [entry for entry in entries if "Skill" in entry[2]["categories"]]
    elif not args.all:
        missing = set(args.folders) - {folder.name for folder, _, _ in entries}
        if missing:
            parser.error(f"unknown extension folders: {sorted(missing)}")
        entries = [entry for entry in entries if entry[0].name in args.folders]
    if not entries:
        parser.error("name at least one folder or pass --skills or --all")

    out.mkdir(parents=True, exist_ok=True)
    manifests_file, index_file = out / "manifests.json", out / "index.json"
    manifests = json.loads(manifests_file.read_text()) if not args.all and manifests_file.exists() else {}
    index = json.loads(index_file.read_text()) if not args.all and index_file.exists() else []
    if not isinstance(index, list):
        parser.error(f"{index_file} is not a list of extensions")
    published = [publish(*entry, out, manifests, index) for entry in entries]
    if args.previous_index:
        if not args.all:
            parser.error("--previous-index requires --all")
        previous = {row["id"]: row for row in json.loads(args.previous_index.read_text())}
        for row in index:
            old = previous.pop(row["id"], {})
            for key in ("downloads", "rating", "appearancePreviews", "size"):
                if key in old and old["version"] == row["version"]:
                    row[key] = old[key]
        index.extend(row for row in previous.values() if row.get("distribution") == "built-in" and row["category"] == "Themes")
    manifests_file.write_text(json.dumps(dict(sorted(manifests.items())), indent=1, ensure_ascii=False) + "\n")
    index.sort(key=lambda entry: entry.get("id", ""))
    index_file.write_text(json.dumps(index, indent=1, ensure_ascii=False) + "\n")
    print(f"Published {len(published)} extensions to {out}: {', '.join(published)}")
    print(f"manifests.json now lists {len(manifests)}, index.json {len(index)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
