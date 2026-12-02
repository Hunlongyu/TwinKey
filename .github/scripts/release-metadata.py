"""Validate a version tag and describe the exact files shipped for that version."""
import argparse
import hashlib
import json
import re
import tomllib
from pathlib import Path
from urllib.parse import quote, urlencode

ROOT = Path(__file__).resolve().parents[2]
WINDOWS_ZIP = "TwinKey-windows-x64.zip"


def version_for(tag):
    def cargo_version(path):
        with path.open("rb") as cargo:
            return tomllib.load(cargo)["package"]["version"]

    version = cargo_version(ROOT / "Cargo.toml")
    versions = [version, cargo_version(ROOT / "android/Cargo.toml"),
                json.loads((ROOT / "android/nsh.json").read_text())["version"]]
    number = r"(?:0|[1-9][0-9]*)"
    if not re.fullmatch(fr"v{number}\.{number}\.{number}", tag) or any(f"v{v}" != tag for v in versions):
        raise ValueError(f"{tag!r} must be a stable vX.Y.Z matching all application versions {versions}")
    return version


def downloads(version):
    return {
        "Android": [
            (f"TwinKey-android-{version}-arm64-v8a.apk", "APK", "ARMv8", "168039", "android"),
            (f"TwinKey-android-{version}-x86_64.apk", "APK", "x64", "87d37c", "android"),
        ],
        "Windows": [(WINDOWS_ZIP, "Portable", "x64", "67b7d1", "")],
        "macOS": [
            ("TwinKey-macos-arm64.dmg", "DMG", "Apple Silicon", "101010", "apple"),
            ("TwinKey-macos-x64.dmg", "DMG", "Intel X64", "139bc7", "apple"),
        ],
        "Linux": [
            ("TwinKey-linux-x64.deb", "DebPackage", "x64", "ff9966", "debian"),
            ("TwinKey-linux-arm64.deb", "DebPackage", "ARM64", "ff9966", "debian"),
        ],
    }


def write_metadata(dist, repository, tag, changelog, notes):
    version = version_for(tag)
    catalog = downloads(version)
    assets = [asset[0] for group in catalog.values() for asset in group]
    checksum = {}
    for name in sorted(assets):
        with (dist / name).open("rb") as file:
            checksum[name] = hashlib.file_digest(file, "sha256").hexdigest()
    base = f"https://github.com/{repository}/releases/download/{tag}"
    manifest = {"id": "local.twinkey.desktop", "version": version, "platforms": {
        "windows-x86_64": {"url": f"{base}/{WINDOWS_ZIP}", "sha256": checksum[WINDOWS_ZIP],
                           "size": (dist / WINDOWS_ZIP).stat().st_size}}}
    (dist / "latest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8", newline="\n")
    (dist / "SHA256SUMS.txt").write_text("".join(f"{digest}  {name}\n" for name, digest in checksum.items()),
                                        encoding="ascii", newline="\n")
    rows = ["**Download based on your OS:**", "", "| OS | Download |", "| --- | --- |"]
    for system, files in catalog.items():
        badges = []
        for name, kind, arch, color, logo in files:
            query = {"style": "flat", "labelColor": "555"}
            if logo:
                query["logo"] = logo
                query["logoColor"] = "3ddc84" if system == "Android" else "white"
            image = f"https://img.shields.io/badge/{kind}-{quote(arch)}-{color}.svg?{urlencode(query)}"
            badges.append(f"[![{kind} {arch}]({image})]({base}/{name})")
        rows.append(f"| {system} | {'<br>'.join(badges)} |")
    rows.extend(["", f"[SHA-256 校验文件]({base}/SHA256SUMS.txt)", "", changelog.read_text(encoding="utf-8").strip()])
    notes.write_text("\n".join(rows).rstrip() + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--dist", type=Path)
    parser.add_argument("--repository", default="Hunlongyu/TwinKey")
    parser.add_argument("--changelog", type=Path)
    parser.add_argument("--notes", type=Path)
    args = parser.parse_args()
    try:
        version_for(args.tag)
        if args.dist:
            if not args.changelog or not args.notes:
                parser.error("--dist requires --changelog and --notes")
            write_metadata(args.dist, args.repository, args.tag, args.changelog, args.notes)
    except (ValueError, OSError) as error:
        parser.error(str(error))
