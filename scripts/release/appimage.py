"""Prepare the AppImage-only desktop template and linuxdeploy update settings."""

import os
import platform
from pathlib import Path


def prepare(template, output, repo, version, machine):
    arch = {"x86_64": "amd64", "aarch64": "aarch64"}[machine]
    owner, project = repo.split("/")
    filename = f"Athas_{version}_{arch}.AppImage"
    update = f"gh-releases-zsync|{owner}|{project}|latest|Athas_*_{arch}.AppImage.zsync"
    desktop = template.read_text(encoding="utf-8").rstrip()
    output.write_text(
        f"{desktop}\n"
        f"X-AppImage-Homepage=https://github.com/{repo}\n"
        "X-AppImage-Name=Athas\n"
        f"X-AppImage-Version={version}\n"
        f"X-AppImage-Arch={machine}\n"
        f"X-AppImage-UpdateURL=https://github.com/{repo}\n",
        encoding="utf-8",
    )
    return filename, update


if __name__ == "__main__":
    desktop = Path(os.environ["RUNNER_TEMP"]) / "Athas.AppImage.desktop"
    filename, update = prepare(
        Path("packaging/linux/athas.desktop"), desktop, os.environ["RELEASE_REPO"],
        os.environ["VERSION"], platform.machine(),
    )
    with open(os.environ["GITHUB_ENV"], "a", encoding="utf-8") as env:
        env.write(f"APPIMAGE_DESKTOP={desktop}\nAPPIMAGE_NAME={filename}\nAPPIMAGE_UPDATE={update}\n")
