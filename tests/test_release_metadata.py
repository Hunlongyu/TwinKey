import hashlib
import importlib.util
import json
import tempfile
import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("release_metadata", ROOT / ".github/scripts/release-metadata.py")
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)
with (ROOT / "Cargo.toml").open("rb") as manifest:
    VERSION = tomllib.load(manifest)["package"]["version"]


class ReleaseMetadata(unittest.TestCase):
    def test_only_stable_matching_tags(self):
        self.assertEqual(release.version_for(f"v{VERSION}"), VERSION)
        for tag in (VERSION, f"v{VERSION}-rc.1", f"v{VERSION}+1", f"v0{VERSION}", "v1234.0.0", "v1.2", "v1x2x3"):
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                release.version_for(tag)

    def test_table_and_checksums_use_the_files_for_this_tag(self):
        with tempfile.TemporaryDirectory() as tmp:
            dist = Path(tmp)
            changelog = dist / "changes.md"
            notes = dist / "notes.md"
            changelog.write_text("## Changes\n\n- Example", encoding="utf-8")
            tag = f"v{VERSION}"
            names = ["TwinKey-windows-x64.zip", "TwinKey-macos-arm64.dmg", "TwinKey-macos-x64.dmg",
                     "TwinKey-linux-arm64.deb", "TwinKey-linux-x64.deb",
                     f"TwinKey-android-{VERSION}-arm64-v8a.apk", f"TwinKey-android-{VERSION}-x86_64.apk"]
            for name in names:
                (dist / name).write_bytes(name.encode())
            release.write_metadata(dist, "example/TwinKey", tag, changelog, notes)
            table = notes.read_text(encoding="utf-8")
            self.assertLess(table.index("| Android |"), table.index("| Windows |"))
            self.assertLess(table.index("| macOS |"), table.index("| Linux |"))
            self.assertTrue(table.endswith("## Changes\n\n- Example\n"))
            self.assertEqual(table.count("[!["), len(names))
            checksums = (dist / "SHA256SUMS.txt").read_text().splitlines()
            for name in names:
                self.assertIn(f"](https://github.com/example/TwinKey/releases/download/{tag}/{name})", table)
                self.assertIn(f"{hashlib.sha256(name.encode()).hexdigest()}  {name}", checksums)
            manifest = json.loads((dist / "latest.json").read_text())
            self.assertEqual(manifest["platforms"]["windows-x86_64"]["size"], len(release.WINDOWS_ZIP))
            (dist / names[1]).unlink()
            with self.assertRaises(FileNotFoundError):
                release.write_metadata(dist, "example/TwinKey", tag, changelog, notes)
