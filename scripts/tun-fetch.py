"""Fetch the pinned Windows x64 TUN runtime without loading the driver."""
from hashlib import sha256
from io import BytesIO
from pathlib import Path
from urllib.request import urlopen
from zipfile import ZipFile

URL = "https://www.wintun.net/builds/wintun-0.14.1.zip"
DIGEST = "07c256185d6ee3652e09fa55c0b673e2624b565e02c4b9091c79ca7d2f24ef51"
DEST = Path(__file__).resolve().parents[1] / ".runtime" / "wintun"


def main():
    with urlopen(URL, timeout=60) as response:
        data = response.read(2 << 20)
    if sha256(data).hexdigest() != DIGEST:
        raise ValueError("Wintun archive SHA-256 mismatch")
    DEST.mkdir(parents=True, exist_ok=True)
    with ZipFile(BytesIO(data)) as archive:
        (DEST / "LICENSE-Wintun.txt").write_bytes(archive.read("wintun/LICENSE.txt"))
        (DEST / "wintun.dll").write_bytes(archive.read("wintun/bin/amd64/wintun.dll"))


if __name__ == "__main__":
    main()
