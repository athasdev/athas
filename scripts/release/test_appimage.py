import tempfile
import unittest
from pathlib import Path

from appimage import prepare


class AppImageTests(unittest.TestCase):
    def test_update_metadata_matches_release_names(self):
        template = Path(__file__).resolve().parents[2] / "packaging/linux/athas.desktop"
        with tempfile.TemporaryDirectory() as directory:
            desktop = Path(directory) / "Athas.desktop"
            for machine, arch in [("x86_64", "amd64"), ("aarch64", "aarch64")]:
                for version in ["1.2.3", "1.2.4-beta.1"]:
                    with self.subTest(machine=machine, version=version):
                        filename, info = prepare(template, desktop, "owner/repo", version, machine)
                        self.assertEqual(filename, f"Athas_{version}_{arch}.AppImage")
                        self.assertEqual(info, f"gh-releases-zsync|owner|repo|latest|Athas_*_{arch}.AppImage.zsync")
                        text = desktop.read_text()
                        self.assertTrue(text.startswith(template.read_text().rstrip()))
                        self.assertIn(f"X-AppImage-Version={version}\n", text)
                        self.assertIn(f"X-AppImage-Arch={machine}\n", text)
                        self.assertIn("X-AppImage-UpdateURL=https://github.com/owner/repo\n", text)
                        self.assertIn("X-AppImage-Homepage=https://github.com/owner/repo\n", text)
                        self.assertEqual(text.count("X-AppImage-Name=Athas\n"), 1)
