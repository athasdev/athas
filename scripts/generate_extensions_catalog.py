#!/usr/bin/env python3
"""Builds local artwork and the test and snapshot fixture from official extensions.

- `extensions/catalog.json`: every official extension manifest (`extensions/official/*/extension.json`),
  with the package each one installs from (`extensions/artifacts.json`) and the folder it has on
  the extensions CDN. Icon themes keep their names
  only; their tables arrive with the installed package.
- `icons/<id>.svg`: each extension's icon, and whether it is drawn in `currentColor`.
- `pierre/`: the built-in Pierre icon themes, with their icons pointed at the embedded assets.
  Rebuilt only when the Tauri app's source tree is beside this one; left as it is otherwise.

Run `python3 scripts/generate_extensions_catalog.py` after the official extensions change.
`extensions::catalog::tests::the_bundled_catalog_matches_the_manifests` fails until you do.

"""

import json
import re
import shutil
from pathlib import Path

from skill_catalog import prepare_skills

ROOT = Path(__file__).resolve().parent.parent
ATHAS = ROOT
OFFICIAL = ATHAS / "extensions" / "official"
ARTIFACTS = ATHAS / "extensions" / "artifacts.json"
PIERRE = ATHAS / "src" / "extensions" / "bundled" / "icon-themes" / "pierre"
OUT = ROOT / "assets" / "extensions"
FIXTURE = ROOT / "extensions" / "catalog.json"
FILE_ICONS = ROOT / "assets" / "file-icons"

ICON_THEME_TABLES = (
    "iconDefinitions",
    "lightIconDefinitions",
    "fileExtensions",
    "filenames",
    "folders",
    "expandedFolders",
)
HEX_COLOR = re.compile(r"#([0-9a-fA-F]{3,8})\b")
BLACK = {"000", "000000", "000f", "000000ff"}


def is_monochrome(svg: str) -> bool:
    """Drawn in one ink: tinted with the text colour instead of shown as it is."""
    if "currentColor" in svg:
        return True
    colors = {match.lower() for match in HEX_COLOR.findall(svg)}
    return not (colors - BLACK)


def registry_path(folder: Path, manifest: dict) -> str:
    skill_path = prepare_skills(folder, manifest)
    if skill_path:
        return skill_path
    extension_id = manifest["id"]
    if manifest.get("agents"):
        return "agents/" + manifest["agents"][0]["id"]
    for prefix, directory in (("athas.mcp.", "mcp"), ("athas.icon-theme.", "icon-theme"), ("athas.sandbox.", "sandboxes"), ("athas.model.", "models")):
        if extension_id.startswith(prefix):
            return f"{directory}/{extension_id.removeprefix(prefix)}"
    if "Integration" in manifest["categories"]:
        return f"integration/{folder.name}"
    if extension_id == "athas.theme.vercel":
        return "theme/vercel"
    return folder.name


def official_entries():
    installed_from = json.loads(ARTIFACTS.read_text())["installations"]
    seen_ids, seen_paths = set(), set()
    for manifest_path in sorted(OFFICIAL.glob("*/extension.json")):
        folder = manifest_path.parent
        manifest = json.loads(manifest_path.read_text())
        extension_id = manifest["id"]
        if extension_id in installed_from:
            manifest["installation"] = installed_from[extension_id]
        path = registry_path(folder, manifest)
        if not re.fullmatch(r"[a-zA-Z0-9._-]+(?:/[a-zA-Z0-9._-]+)*", path) or any(part in (".", "..") for part in path.split("/")):
            raise ValueError(f"Invalid registry path: {path}")
        if extension_id in seen_ids or path in seen_paths:
            raise ValueError(f"Duplicate registry entry: {extension_id} at {path}")
        seen_ids.add(extension_id)
        seen_paths.add(path)
        yield folder, path, manifest


def build_catalog() -> int:
    icons_dir = OUT / "icons"
    if icons_dir.exists():
        shutil.rmtree(icons_dir)
    icons_dir.mkdir(parents=True)

    entries = []
    for folder, path, manifest in official_entries():
        extension_id = manifest["id"]
        for theme in manifest.get("icons", []):
            for table in ICON_THEME_TABLES:
                theme.pop(table, None)
        entry = {"path": path, "manifest": manifest}
        icon = folder / "icon.svg"
        if icon.exists():
            svg = icon.read_text()
            shutil.copyfile(icon, icons_dir / f"{extension_id}.svg")
            entry["icon"] = f"extensions/icons/{extension_id}.svg"
            entry["monochromeIcon"] = is_monochrome(svg)
        entries.append(entry)

    entries.sort(key=lambda entry: entry["path"])
    catalog = {"version": 1, "extensions": entries}
    FIXTURE.write_text(json.dumps(catalog, indent=1, ensure_ascii=False) + "\n")
    monochrome = sorted(entry["icon"] for entry in entries if entry.get("monochromeIcon"))
    (OUT / "monochrome-icons.txt").write_text("".join(f"{path}\n" for path in monochrome))
    marks = {
        agent["id"]: {"name": agent["name"], "icon": agent.get("icon") or entry.get("icon"), "monochrome": entry.get("monochromeIcon", False)}
        for entry in entries
        for agent in entry["manifest"].get("agents", [])
    }
    (OUT / "agent-marks.json").write_text(json.dumps(marks, indent=2, ensure_ascii=False) + "\n")
    return len(entries)


def build_pierre() -> None:
    """The file tree already embeds the Complete icons; the rest are copied next to the themes.

    The source is the Tauri app's; without it the themes already written stay where they are."""
    if not (PIERRE / "extension.json").exists():
        print(f"{PIERRE.relative_to(ROOT.parent)} is not here; leaving assets/extensions/pierre alone")
        return
    out = OUT / "pierre"
    if out.exists():
        shutil.rmtree(out)
    (out / "icons").mkdir(parents=True)
    manifest = json.loads((PIERRE / "extension.json").read_text())
    manifest.pop("bundled", None)

    def embedded(definition: str) -> str:
        name = definition.removeprefix("./icons/")
        if (FILE_ICONS / name).exists():
            return f"file-icons/{name}"
        shutil.copyfile(PIERRE / "icons" / name, out / "icons" / name)
        return f"extensions/pierre/icons/{name}"

    for theme in manifest["icons"]:
        for table in ("iconDefinitions", "lightIconDefinitions"):
            if table in theme:
                theme[table] = {key: embedded(value) for key, value in theme[table].items()}
    (out / "extension.json").write_text(json.dumps(manifest, indent=1, ensure_ascii=False) + "\n")
    if (PIERRE / "LICENSE").exists():
        shutil.copyfile(PIERRE / "LICENSE", out / "LICENSE")


if __name__ == "__main__":
    count = build_catalog()
    build_pierre()
    print(f"Wrote {count} extensions to {OUT.relative_to(ROOT)}")
