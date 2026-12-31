"""Pinned upstream sing-box distributions used by the downloader and packaging."""
from dataclasses import dataclass
import hashlib


VERSION = "1.14.12"
SOURCE = f"https://github.com/SagerNet/sing-box/tree/v{VERSION}"
LICENSE = "LICENSE-sing-box.txt"


@dataclass(frozen=True)
class Release:
    binary: str
    asset_id: int
    archive_sha256: str
    binary_sha256: str
    license_sha256: str  # Upstream notice followed by the complete GPLv3 text.


# Archive digests from https://api.github.com/repos/SagerNet/sing-box/releases/tags/v1.14.12
# Keep the executable hashes in sync with the privileged TUN staging checks.
RELEASES = {
    "windows": Release(
        "sing-box.exe", 959052444,
        "9ac21f14aa2b5e7c9f93109959403fcdbce16932af774e134c34f0ee0da89a47",
        "a6537f3611a5b3859569d4669cc25668d6989d90b2345782e8b94754a7fd168c",
        "c681d9bdbe95817f3f6b8224e91560d1411edeeb2c4d3fcaa1f3df62ae068315",
    ),
    "linux": Release(
        "sing-box", 959047820,
        "46c37c49897680f296d2af2b142ddc02fce6f9db139ffbf51b61389f6c22be2a",
        "e65b2468a3da341e2e12f0497014d3ce8456d512483f512f4e629721e61ebe0c",
        "1fcb6f12ef0d79a2edf491ff8764fc8b2c74dae215c6fe185054fd34dfe84c0d",
    ),
}


def verify(platform, directory):
    release = RELEASES[platform]
    for name, digest in [(release.binary, release.binary_sha256), (LICENSE, release.license_sha256)]:
        path = directory / name
        actual = hashlib.sha256()
        with path.open("rb") as src:
            for block in iter(lambda: src.read(1024 * 1024), b""):
                actual.update(block)
        if actual.hexdigest() != digest:
            raise ValueError(f"Unexpected {path}, run scripts/fetch-sing-box.py --platform {platform}")
