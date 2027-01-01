#!/usr/bin/env python3
"""Download pinned rule files and the AppImage runtime only for packaging."""
from pathlib import Path
import hashlib
import http.client
import io
import urllib.request
import concurrent.futures
import zipfile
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
# Upstream removes old rules and replaces the continuous AppImage runtime.
# This release contains the same pinned files, including the runtime prefix.
ARCHIVE = "https://github.com/imzhy/RayKoi/releases/download/v0.4.3-alpha/RayKoi-0.4.3-alpha"
ZIP_SHA256 = "f74f76a25be90681f1afb55769c92f6f8caaeedd13ba62049330eed2bd48e6bb"
MAX_FILE = 32 * 1024 * 1024


def save(name, data, expected):
    if hashlib.sha256(data).hexdigest() != expected:
        raise ValueError(f"Unexpected SHA-256 digest for {name}")
    (ROOT / name).write_bytes(data)
    print("Verified", name)


def fetch(entry):
    repo, tag, name, asset_id, expected = entry
    for url in (f"https://api.github.com/repos/{repo}/releases/assets/{asset_id}",
                f"https://github.com/{repo}/releases/download/{tag}/{name}"):
        try:
            req = urllib.request.Request(url, headers={"Accept": "application/octet-stream"})
            with urllib.request.urlopen(req, timeout=90) as remote:
                data = remote.read(MAX_FILE)
            save(name, data, expected)
            return None
        except (OSError, http.client.HTTPException, ValueError) as err:
            print(name, err)
    return name, expected


def restore(missing):
    if "runtime-x86_64" in missing:
        with urllib.request.urlopen(ARCHIVE + "-linux-x64.AppImage", timeout=90) as remote:
            save("runtime-x86_64", remote.read(944632), missing.pop("runtime-x86_64"))
    if missing:
        with urllib.request.urlopen(ARCHIVE + "-windows-x64.zip", timeout=90) as remote:
            data = remote.read(80 * 1024 * 1024)
        if hashlib.sha256(data).hexdigest() != ZIP_SHA256:
            raise ValueError("Unexpected SHA-256 digest for RayKoi rules archive")
        with zipfile.ZipFile(io.BytesIO(data)) as archive:
            for name, expected in missing.items():
                with archive.open("RayKoi-0.4.3-alpha-windows-x64/" + name) as src:
                    save(name, src.read(MAX_FILE), expected)


if __name__ == "__main__":
    ROOT.mkdir(parents=True, exist_ok=True)
    with concurrent.futures.ThreadPoolExecutor(3) as pool:
        missing = dict(result for result in pool.map(fetch, ASSETS) if result)
    restore(missing)
    generate(ROOT)
