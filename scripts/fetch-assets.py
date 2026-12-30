#!/usr/bin/env python3
"""Download pinned rule files and the AppImage runtime only for packaging."""
from pathlib import Path
import hashlib
import urllib.request
import concurrent.futures
from singbox_geo import generate

ROOT = Path(__file__).resolve().parents[1] / ".runtime" / "assets"
RULES = "Loyalsoldier/v2ray-rules-dat"
VERSION = "202612272203"
ASSETS = [
    (RULES, VERSION, "geoip.dat", 954689281, "ee2eef2e340ee28729eb2a81929e20fc4662a98151f893f1a04bf4b275606ffc"),
    (RULES, VERSION, "geosite.dat", 954689344, "e67c75a7b9679e34f46bc0818d2549c573a9ce5a3190982f61590b2957f559ad"),
    ("AppImage/type2-runtime", "continuous", "runtime-x86_64", 657374641,
     "617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46"),
]


def fetch(entry):
    repo, tag, name, asset_id, expected = entry
    for url in (f"https://api.github.com/repos/{repo}/releases/assets/{asset_id}",
                f"https://github.com/{repo}/releases/download/{tag}/{name}"):
        try:
            req = urllib.request.Request(url, headers={"Accept": "application/octet-stream"})
            with urllib.request.urlopen(req, timeout=90) as remote:
                data = remote.read(32 * 1024 * 1024)
            if hashlib.sha256(data).hexdigest() == expected:
                (ROOT / name).write_bytes(data)
                print("Verified", name)
                return
        except OSError as err:
            print(name, err)
    raise RuntimeError(f"Could not verify {name}")


if __name__ == "__main__":
    ROOT.mkdir(parents=True, exist_ok=True)
    with concurrent.futures.ThreadPoolExecutor(3) as pool:
        list(pool.map(fetch, ASSETS))
    generate(ROOT)
