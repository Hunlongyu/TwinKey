"""Write portable ZIP metadata for GitHub Releases and the NSH updater."""

import argparse
import hashlib
import json
import tomllib
from pathlib import Path


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("dist", type=Path)
parser.add_argument("--tag", help="require the tag to match the packaged Cargo version")
args = parser.parse_args()

with (Path(__file__).resolve().parents[2] / "Cargo.toml").open("rb") as cargo:
    version = tomllib.load(cargo)["package"]["version"]
tag = f"v{version}"
if args.tag is not None and args.tag != tag:
    parser.error(f"release tag {args.tag!r} does not match Cargo version {version!r}")

archive = args.dist / "TwinKey-windows-x64.zip"
with archive.open("rb") as package:
    digest = hashlib.file_digest(package, "sha256").hexdigest()
asset = {
    "url": f"https://github.com/Hunlongyu/TwinKey/releases/download/{tag}/{archive.name}",
    "sha256": digest,
    "size": archive.stat().st_size,
}
manifest = {
    "id": "local.twinkey.desktop",
    "version": version,
    "platforms": {"windows-x86_64": asset},
}
(args.dist / "latest.json").write_text(
    json.dumps(manifest, indent=2) + "\n", encoding="utf-8", newline="\n"
)
(args.dist / "SHA256SUMS.txt").write_text(
    f"{digest}  {archive.name}\n", encoding="ascii", newline="\n"
)
