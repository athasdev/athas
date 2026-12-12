"""Build the bundled and published skill entries from the same reviewed Markdown."""

from pathlib import Path


def prepare_skills(folder: Path, manifest: dict) -> str | None:
    if "Skill" not in manifest.get("categories", []):
        return None
    skills = manifest.get("skills", []) + manifest.get("contributes", {}).get("skills", [])
    if len(skills) != 1 or skills[0]["path"] != "SKILL.md":
        raise ValueError(f"{folder}: expected one SKILL.md contribution")
    name = folder.name.removeprefix("skill-")
    if not name or not all(c.isascii() and (c.isalnum() or c in "-_") for c in name):
        raise ValueError(f"{folder}: invalid skill name")
    markdown = (folder / "SKILL.md").read_text(encoding="utf-8")
    if not markdown.strip() or len(markdown.encode()) > 256 * 1024:
        raise ValueError(f"{folder}: empty or oversized SKILL.md")
    skills[0]["content"] = markdown
    return f"skills/{name}"
