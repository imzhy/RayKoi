#!/usr/bin/env python3
"""Install pinned, SHA-256 checked Xray distributions. Requires Python 3.8+."""

import argparse
import hashlib
import http.client
import io
import os
import tempfile
import urllib.request
import zipfile
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
VERSION = "v26.12.22"
REPO = "XTLS/Xray-core"
# GitHub release assets[].digest, pinned independently of the download URL.
# https://api.github.com/repos/XTLS/Xray-core/releases/tags/v26.12.22
ASSETS = {
    "linux": ("xray", 922447530, "70d9c5eaee8950b117c1a00ee118ae1e65d3bfd4217c7447a4b37b0cb9d7d34e"),
    "windows": ("xray.exe", 922437879, "911102b2e68f91e38c44a54081657c25c586a1f4119a809b68e24c2e382a369d"),
}
MAX_SIZE = 32 * 1024 * 1024


def write_file(destination, data, mode):
    # Replace atomically, even when upgrading from another version.
    out = tempfile.NamedTemporaryFile(dir=destination.parent, delete=False)
    temporary = Path(out.name)
    try:
        with out:
            out.write(data)
        temporary.chmod(mode)
        os.replace(temporary, destination)
    finally:
        temporary.unlink(missing_ok=True)


def download(filename, asset_id):
    url = f"https://github.com/{REPO}/releases/download/{VERSION}/{filename}"
    try:
        with urllib.request.urlopen(url, timeout=60) as src:
            return src.read(MAX_SIZE)
    except (OSError, http.client.HTTPException):
        api = f"https://api.github.com/repos/{REPO}/releases/assets/{asset_id}"
        request = urllib.request.Request(api, headers={"Accept": "application/octet-stream"})
        with urllib.request.urlopen(request, timeout=60) as src:
            return src.read(MAX_SIZE)


def install(platform, archive_dir):
    binary, asset_id, digest = ASSETS[platform]
    filename = f"Xray-{platform}-64.zip"
    if archive_dir:
        with (archive_dir / filename).open("rb") as src:
            data = src.read(MAX_SIZE)
    else:
        data = download(filename, asset_id)
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"{filename} has an unexpected SHA-256 digest")

    # Extract only the executable and its license. Never trust paths in an archive.
    with zipfile.ZipFile(io.BytesIO(data)) as package:
        executable = package.read(binary)
        license_text = package.read("LICENSE")
    directory = ROOT / ".runtime" / platform
    directory.mkdir(parents=True, exist_ok=True)
    write_file(directory / "LICENSE", license_text, 0o644)
    write_file(directory / binary, executable, 0o755)
    print(f"Verified Xray {VERSION} ({platform} x86_64) -> {directory / binary}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--platform", choices=["linux", "windows", "all"], default="all")
    parser.add_argument("--archive-dir", type=Path, help="Use local Xray-<platform>-64.zip files")
    args = parser.parse_args()
    for target in ASSETS if args.platform == "all" else [args.platform]:
        try:
            install(target, args.archive_dir)
        except (OSError, ValueError, KeyError, zipfile.BadZipFile, http.client.HTTPException) as exc:
            parser.error(f"{target}: {exc}")


if __name__ == "__main__":
    main()
