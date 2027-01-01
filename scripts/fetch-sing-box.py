#!/usr/bin/env python3
"""Install the official sing-box binaries for TUIC and Hysteria2 (Python 3.8+)."""
import argparse
import hashlib
import http.client
import io
from pathlib import Path
import tarfile
import tempfile
import urllib.request
import zipfile

from sing_box import LICENSE, RELEASES, VERSION, verify


ROOT = Path(__file__).resolve().parents[1]
GPL_SHA256 = "3972dc9744f6499f0f9b2dbf76696f2ae7ad8af9b23dde66d6af86c9dfb36986"
MAX_SIZE = 40 * 1024 * 1024


def read_verified(folder, name, digest, *urls):
    if folder:
        with (folder / name).open("rb") as src:
            data = src.read(MAX_SIZE)
    else:
        for url in urls:
            try:
                req = urllib.request.Request(url, headers={"Accept": "application/octet-stream"})
                with urllib.request.urlopen(req, timeout=90) as src:
                    data = src.read(MAX_SIZE)
                break
            except (OSError, http.client.HTTPException):
                if url == urls[-1]:
                    raise
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"Unexpected SHA-256 digest for {name}")
    return data


def install(platform, folder, gpl):
    release = RELEASES[platform]
    prefix = f"sing-box-{VERSION}-{platform}-amd64"
    name = prefix + (".zip" if platform == "windows" else ".tar.gz")
    data = read_verified(
        folder, name, release.archive_sha256,
        f"https://github.com/SagerNet/sing-box/releases/download/v{VERSION}/{name}",
        f"https://api.github.com/repos/SagerNet/sing-box/releases/assets/{release.asset_id}",
    )
    # Extract only the two known files. libcronet is for NaiveProxy, not QUIC.
    binary = f"{prefix}/{release.binary}"
    notice = f"{prefix}/LICENSE"
    if platform == "windows":
        with zipfile.ZipFile(io.BytesIO(data)) as package:
            exe = package.read(binary)
            text = package.read(notice)
    else:
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as package:
            exe = package.extractfile(binary).read()
            text = package.extractfile(notice).read()
    directory = ROOT / ".runtime" / platform
    directory.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=directory) as tmp:
        stage = Path(tmp)
        (stage / release.binary).write_bytes(exe)
        (stage / LICENSE).write_bytes(text.rstrip() + b"\n\n" + gpl)
        verify(platform, stage)
        for filename, mode in [(LICENSE, 0o644), (release.binary, 0o755)]:
            (stage / filename).chmod(mode)
            (stage / filename).replace(directory / filename)
    print(f"Verified sing-box {VERSION} ({platform} x86_64) -> {directory / release.binary}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--platform", choices=[*RELEASES, "all"], default="all")
    parser.add_argument("--archive-dir", type=Path, help="Local upstream archives and gpl-3.0.txt")
    args = parser.parse_args()
    try:
        shared_license = ROOT / ".runtime" / "assets" / "gpl-3.0.txt"
        gpl = read_verified(args.archive_dir, "gpl-3.0.txt", GPL_SHA256,
                            shared_license.as_uri(),
                            "https://www.gnu.org/licenses/gpl-3.0.txt")
        for target in RELEASES if args.platform == "all" else [args.platform]:
            install(target, args.archive_dir, gpl)
    except (OSError, ValueError, KeyError, zipfile.BadZipFile, tarfile.TarError,
            http.client.HTTPException) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
