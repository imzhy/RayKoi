#!/usr/bin/env python3
"""Build a portable x64 package with Xray and sing-box."""
import argparse
import json
import mmap
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import zipfile

if __package__:
    from . import sing_box
    from .bundle_linux import bundle_linux, sha256
else:
    import sing_box
    from bundle_linux import bundle_linux, sha256

ROOT = Path(__file__).resolve().parents[1]
TARGETS = {
    "linux": ("x86_64-unknown-linux-gnu", ""),
    "windows": ("x86_64-pc-windows-gnu", ".exe"),
}
LINUX_GLIBC = (2, 31)


def check_mingw_imports(client):
    # Older MinGW kernel32 import libraries can produce a working link but
    # an executable that exits with STATUS_ENTRYPOINT_NOT_FOUND before main.
    tool = shutil.which("x86_64-w64-mingw32-objdump") or "objdump"
    info = subprocess.check_output([tool, "-p", client], env=dict(os.environ, LC_ALL="C"),
                                   text=True, errors="replace")
    imports = re.split(r"DLL Name:\s*", info, flags=re.IGNORECASE)
    if len(imports) < 2:
        raise ValueError(f"Cannot read Windows imports in {client}")
    for block in imports[1:]:
        if block.splitlines()[0].strip().lower() == "kernel32.dll" and re.search(
            r"\b(?:WaitOnAddress|WakeByAddressAll|WakeByAddressSingle)\b", block
        ):
            raise ValueError("Incorrect kernel32.dll synchronization imports. "
                             "Relink with a current MinGW-w64 toolchain (tested with 12).")


def check_linux_binaries(client, xray, singbox, *libraries):
    """Reject binaries that the oldest supported loader cannot start."""
    for path in (client, xray, singbox, *libraries):
        with path.open("rb") as stream:
            header = stream.read(20)
        # ELF64, little endian, x86-64.
        if header[:6] != b"\x7fELF\x02\x01" or header[18:20] != b"\x3e\x00":
            raise ValueError(f"Expected an x86-64 Linux ELF file: {path}")
        info = subprocess.check_output(["readelf", "-W", "-V", path], text=True)
        versions = [tuple(map(int, v.split(".")))
                    for v in re.findall(r"\bGLIBC_(\d+(?:\.\d+)+)\b", info)]
        # The pinned Go cores are statically linked. RayKoi always links glibc.
        if not versions and path == client:
            raise ValueError(f"Cannot determine glibc requirement for {path}")
        if versions and max(versions) > LINUX_GLIBC:
            required = ".".join(map(str, max(versions)))
            raise ValueError(f"{path} requires glibc {required}. Rebuild on Ubuntu 20.04 with scripts/build-linux.sh.")


def check_desktop_build(target, client, packages):
    # A dev build can resolve every SVG on the build machine, yet ship
    # just the path to Cargo's source cache. Check the actual icon bytes.
    assets = next(p for p in packages if p["name"] == "gpui-kit-assets")
    folder = Path(assets["manifest_path"]).parent / "assets" / "icons"
    icons = ("network", "globe", "plus", "check", "copy", "play", "loader",
             "square", "circle-alert", "info")
    # Linux's retry marker is in RayKoi itself. Also require the one emitted
    # by the patched GPUI renderer so a plain cargo build cannot be released.
    markers = [b"RAYKOI_RENDERER_FALLBACK="]
    if target == TARGETS["linux"][0]:
        markers.append(b"RAYKOI_RENDERER=hardware")
    with client.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as binary:
        if any(binary.find(token) < 0 for token in markers):
            raise ValueError("Missing renderer fallback. Use the RayKoi desktop build scripts.")
        if binary.find((ROOT / "assets/raykoi-256.png").read_bytes()) < 0:
            raise ValueError("Missing RayKoi logo. Rebuild the desktop client.")
        missing = [name for name in icons if binary.find((folder / f"{name}.svg").read_bytes()) < 0]
    if missing:
        raise ValueError("GPUI icons missing from executable: " + ", ".join(missing)
                         + ". Rebuild with rust-embed/debug-embed enabled.")


def notices(target, path, client):
    raw = subprocess.check_output([
        "cargo", "metadata", "--format-version", "1", "--locked", "--offline",
        "--filter-platform", target,
    ], cwd=ROOT)
    meta = json.loads(raw)
    check_desktop_build(target, client, meta["packages"])
    lines = ["RayKoi third-party Rust packages", ""]
    if target == TARGETS["linux"][0]:
        lines += [
            "Modified gpui_renderer_wgpu 0.3.0 (Apache-2.0) for Linux.",
            "RayKoi clamps GPU limits to adapter support, turns off the Vulkan",
            "instance DEBUG flag and supports a separate software selection.",
            "Modified gpui_platform_linux 0.3.0 (Apache-2.0) to prefer an opaque",
            "X11 visual when available. See scripts/build-linux.sh.", "",
            "Bundled Linux software renderer and Vulkan loader from Ubuntu 20.04.",
            "The ICD path is relative to its manifest. Private dependencies",
            "are loaded by absolute path from the application directory.",
            "See runtime/manifest.json for source versions and checksums",
            "and runtime/licenses/ for the corresponding copyright and license texts.",
            "AppImage type2-runtime (AppImage only) | MIT | https://github.com/AppImage/type2-runtime", ""
        ]
    else:
        lines += [
            "Modified gpui_renderer_d3d11 0.3.0 (Apache-2.0) for Windows.",
            "RayKoi tries D3D11 hardware first and supports the Windows WARP",
            "software renderer, device recovery, DirectComposition for Mica",
            "and an opaque HWND fallback.",
            "Wintun 0.14.1 | https://www.wintun.net/ | LICENSE-Wintun.txt", ""
        ]
    lines += [
        "Xray-core 26.12.22 | MPL-2.0 | https://github.com/XTLS/Xray-core",
        f"sing-box {sing_box.VERSION} | GPL-3.0-or-later | {sing_box.LICENSE}",
        f"Source for the unmodified sing-box executable | {sing_box.SOURCE}",
        "geoip.dat, geosite.dat | https://github.com/Loyalsoldier/v2ray-rules-dat/releases/tag/202612272203",
        "GeoLite2 data created by MaxMind, available from https://www.maxmind.com",
        "Domain lists | https://github.com/v2fly/domain-list-community", ""
    ]
    texts = {}
    for pkg in sorted(meta["packages"], key=lambda p: (p["name"], p["version"])):
        if pkg["id"] == meta["resolve"]["root"]:
            version = pkg["version"]
            continue
        root = Path(pkg["manifest_path"]).parent
        refs = []
        for item in sorted(root.iterdir()):
            if item.name.upper().startswith(("LICENSE", "LICENCE", "NOTICE", "COPYING")) and item.is_file():
                body = item.read_text(encoding="utf-8", errors="replace").strip()
                if body:
                    idx = texts.setdefault(body, len(texts) + 1)
                    refs.append(f"{item.name} [{idx}]")
        name, release = pkg["name"], pkg["version"]
        lines.append(f"{name} {release} | {pkg['license'] or 'see crate'} | "
                     f"https://crates.io/crates/{name}/{release} | {' '.join(refs)}")
    for body, idx in texts.items():
        lines.extend(["", f"======= [{idx}] =======", body])
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return version


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=TARGETS)
    parser.add_argument("client", type=Path)
    parser.add_argument("--runtime", type=Path, help="Directory with both proxy cores and their licenses")
    parser.add_argument("--msvc", action="store_true", help="Use the native Windows dependency list")
    args = parser.parse_args()
    platform = args.platform
    target, ext = TARGETS[platform]
    if args.msvc:
        if platform != "windows":
            parser.error("--msvc requires a Windows client")
        target = "x86_64-pc-windows-msvc"
    runtime = args.runtime or ROOT / ".runtime" / platform
    sing_box.verify(platform, runtime)
    entries = {
        "raykoi" + ext: args.client,
        "xray" + ext: runtime / ("xray" + ext),
        "sing-box" + ext: runtime / ("sing-box" + ext),
        sing_box.LICENSE: runtime / sing_box.LICENSE,
        "LICENSE": ROOT / "LICENSE",
        "LICENSE-Xray.txt": runtime / "LICENSE",
        "README.md": ROOT / "README.md",
    }
    for asset in ["geoip.dat", "geosite.dat", "geoip-cn.json", "geosite-cn.json"]:
        entries[asset] = ROOT / ".runtime" / "assets" / asset
    for doc in (ROOT / "docs").glob("*.md"):
        entries["docs/" + doc.name] = doc
    if platform == "windows":
        if not args.msvc:
            check_mingw_imports(args.client)
        for file in ["wintun.dll", "LICENSE-Wintun.txt"]:
            entries[file] = ROOT / ".runtime" / "wintun" / file
    out = ROOT / "dist"
    out.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory() as temp:
        notice = Path(temp) / "THIRD-PARTY-NOTICES.txt"
        version = notices(target, notice, args.client)
        entries[notice.name] = notice
        name = f"RayKoi-{version}-{platform}-x64"
        if platform == "windows":
            output = out / (name + ".zip")
            with zipfile.ZipFile(output, "w", compression=zipfile.ZIP_DEFLATED) as archive:
                for dest, src in entries.items():
                    archive.write(src, f"{name}/{dest}")
        else:
            runtime_dir = Path(temp) / "runtime"
            libraries = bundle_linux(runtime_dir)
            check_linux_binaries(entries["raykoi"], entries["xray"], entries["sing-box"], *libraries)
            for path in sorted(runtime_dir.rglob("*")):
                if path.is_file():
                    entries[path.relative_to(temp).as_posix()] = path
            output = out / (name + ".tar.gz")
            with tarfile.open(output, "w:gz", compresslevel=6) as archive:
                for dest, src in entries.items():
                    info = archive.gettarinfo(str(src.resolve()), f"{name}/{dest}")
                    info.uid = info.gid = 0
                    info.uname = info.gname = "root"
                    info.mode = 0o755 if dest in ("raykoi", "xray", "sing-box") else 0o644
                    with src.open("rb") as file:
                        archive.addfile(info, file)
    print(f"{sha256(output)}  {output.name}")


if __name__ == "__main__":
    main()
