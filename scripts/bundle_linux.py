"""Stage Focal's software Vulkan stack without changing the host loader paths."""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess


LIB_DIR = Path("/usr/lib/x86_64-linux-gnu")
LOADER = "libvulkan.so.1"
DRIVER = "libvulkan_lvp.so"
ICD = "lvp_icd.x86_64.json"
# Never copy the C runtime, desktop stack or vendor graphics drivers out of
# the build machine. Reject unreviewed ABI changes instead of silently adding
# a dependency which may be missing from an older or newer installation.
SYSTEM = {
    "ld-linux-x86-64.so.2", "libc.so.6", "libdl.so.2", "libm.so.6",
    "libpthread.so.0", "librt.so.1", "libgcc_s.so.1", "libstdc++.so.6",
    "libwayland-client.so.0", "libxcb.so.1", "libdrm.so.2",
}
PRELOAD = Path(__file__).with_name("lavapipe-libraries.txt").read_text().splitlines()
PRIVATE = set(PRELOAD)


def output(*args):
    return subprocess.check_output(args, text=True, env=dict(os.environ, LC_ALL="C")).strip()


def needed(path):
    info = output("readelf", "-W", "-d", path)
    # RayKoi preloads this by absolute path, then wgpu opens it by SONAME.
    if re.findall(r"\(SONAME\).*?\[([^\]]+)\]", info) != [path.name]:
        raise ValueError(f"Unexpected SONAME for {path.name}")
    deps = set(re.findall(r"\(NEEDED\).*?\[([^\]]+)\]", info))
    paths = re.findall(r"\((?:RUNPATH|RPATH)\).*?\[([^\]]*)\]", info)
    if "(NULL)" not in info or deps - SYSTEM - PRIVATE:
        raise ValueError(f"Review dependencies of {path.name}: {sorted(deps - SYSTEM - PRIVATE)}")
    return deps & PRIVATE, paths


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def provenance(source, licenses):
    # Query the actual binary package, including epoch and Ubuntu revision.
    # Focal may record /lib instead of /usr/lib on a merged /usr filesystem.
    match = "*/lib/x86_64-linux-gnu/" + source.resolve().name
    owner = output("dpkg-query", "-S", match).split(": ")[0]
    fields = "${Package} ${Version} ${source:Package} ${source:Version}"
    pkg, version, src, release = output("dpkg-query", "-W", "-f=" + fields, owner).split()
    copyright_file = Path("/usr/share/doc") / pkg / "copyright"
    shutil.copyfile(copyright_file, licenses / (pkg + ".txt"))
    text = copyright_file.read_text(encoding="utf-8", errors="replace")
    for path in set(re.findall(r"/usr/share/common-licenses/[A-Za-z0-9.+-]+", text)):
        common = Path(path.rstrip("."))
        if common.is_file():
            shutil.copyfile(common, licenses / (common.name + ".txt"))
    return {
        "package": pkg, "version": version,
        "source": f"https://launchpad.net/ubuntu/+source/{src}/{release}",
    }


def bundle_linux(root):
    licenses = root / "licenses"
    sw = root / "lavapipe"
    for directory in (licenses, sw, root / "vulkan"):
        directory.mkdir(parents=True)
    icd = json.loads((Path("/usr/share/vulkan/icd.d") / ICD).read_text())
    if Path(icd["ICD"]["library_path"]).name != DRIVER:
        raise ValueError("Unexpected Mesa software ICD")
    # Include a directory component so the loader resolves against the JSON
    # location, not against ld.so's default search path or the working directory.
    icd["ICD"]["library_path"] = "./" + DRIVER
    (sw / ICD).write_text(json.dumps(icd, indent=2) + "\n")
    pending = {LOADER, DRIVER}
    manifest = {}
    while pending:
        name = min(pending)
        pending.remove(name)
        source = LIB_DIR / name
        if not source.is_file():
            source = Path("/lib/x86_64-linux-gnu") / name
        dest = (root / "vulkan" if name == LOADER else sw) / name
        deps, _ = needed(source)
        shutil.copyfile(source, dest)
        # Preserve PT_NOTE. Rewriting Focal's libvulkan_lvp.so with patchelf
        # 0.10 breaks Mesa's build-id lookup during vkCreateDevice.
        manifest[name] = dict(provenance(source, licenses), sha256=sha256(source))
        pending.update(deps - manifest.keys())
    (root / "manifest.json").write_text(json.dumps(manifest, sort_keys=True, indent=2) + "\n")
    return verify_runtime(root)


def verify_runtime(root):
    """Check the extracted package without executing code from the archive."""
    sw = root / "lavapipe"
    icd = json.loads((sw / ICD).read_text())
    if icd["ICD"]["library_path"] != "./" + DRIVER or not icd["ICD"]["api_version"]:
        raise ValueError("Expected a relocatable lavapipe ICD")
    manifest = json.loads((root / "manifest.json").read_text())
    if set((root / "vulkan").iterdir()) != {root / "vulkan" / LOADER} or (
        {p.name for p in sw.iterdir()} != (manifest.keys() - {LOADER}) | {ICD}
    ):
        raise ValueError("Unexpected files in the Vulkan library directories")
    libraries = []
    required = {LOADER, DRIVER}
    for name, item in manifest.items():
        if name not in PRIVATE | {LOADER, DRIVER}:
            raise ValueError(f"Unrecognized runtime library: {name}")
        lib = (root / "vulkan" if name == LOADER else sw) / name
        if sha256(lib) != item["sha256"]:
            raise ValueError(f"Runtime checksum mismatch: {name}")
        if (not re.fullmatch(r"[a-z0-9][a-z0-9+.-]+", item["package"]) or
                not (root / "licenses" / (item["package"] + ".txt")).is_file()):
            raise ValueError(f"Missing license for {name}")
        deps, paths = needed(lib)
        origin = ["$ORIGIN/../lib"] if name == "libLLVM-12.so.1" else []
        if paths != origin or (name == LOADER and deps):
            raise ValueError(f"Unexpected runtime search path for {name}: {paths}")
        if name in PRIVATE and not deps.issubset(PRELOAD[:PRELOAD.index(name)]):
            raise ValueError(f"Wrong private library load order for {name}")
        required.update(deps)
        libraries.append(lib)
    if required != manifest.keys() or required != PRIVATE | {LOADER, DRIVER}:
        raise ValueError(f"Incomplete Vulkan runtime: {required ^ manifest.keys()}")
    return libraries
