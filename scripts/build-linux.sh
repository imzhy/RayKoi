#!/usr/bin/env bash
# One Linux x64 program. Use a glibc 2.31 build environment for distribution.
set -euo pipefail
cd "$(dirname "$0")/.."
probe=false
if [[ "${1:-}" == --probe ]]; then
    probe=true
    cd probes/gpui-focal
    shift
fi
if ! { [[ $# == 0 ]] || [[ $# == 2 && "$1" == --jobs && "$2" =~ ^[1-9][0-9]*$ ]]; }; then
    echo "usage: bash scripts/build-linux.sh [--probe] [--jobs N]" >&2
    exit 2
fi
if [[ "$(uname -sm)" != 'Linux x86_64' ]]; then
    echo "Use an x86_64 Linux build environment." >&2
    exit 1
fi
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
mkdir -p "$CARGO_TARGET_DIR"
CARGO_TARGET_DIR=$(realpath "$CARGO_TARGET_DIR")
stage="$CARGO_TARGET_DIR/gpui-linux"

# Resolve the two GPUI sources from the locked graph before compiling. Only
# patch private copies. A build produces a single application, never a second
# version selected by a launcher. The application code stays in the source tree.
python3 - "$stage" <<'PY'
import json
from pathlib import Path
from shutil import copyfile, copytree
import subprocess
import sys

stage = Path(sys.argv[1])
meta = json.loads(subprocess.check_output([
    "cargo", "metadata", "--format-version", "1", "--locked",
    "--filter-platform", "x86_64-unknown-linux-gnu",
]))
deps = {"gpui_renderer_wgpu": "renderer", "gpui_platform_linux": "platform"}
for crate, folder in deps.items():
    packages = [p for p in meta["packages"] if p["name"] == crate]
    if len(packages) != 1 or packages[0]["version"] != "0.3.0":
        raise SystemExit(f"Unexpected {crate} version. Review the GPUI patches first.")
    copytree(Path(packages[0]["manifest_path"]).parent, stage / folder, dirs_exist_ok=True)

# GPUI 0.3.0 chooses an ARGB visual before WindowOptions.window_background is
# applied. Old lavapipe can present 24-bit images to a 32-bit X11 window and
# silently lose every frame. RayKoi uses only opaque windows. Pick RGB if
# available, otherwise inherit the screen visual. No changes to Wayland.
# https://github.com/zed-industries/gpui/issues/192
x11 = stage / "platform/src/linux/x11/window.rs"
original = '''        let visual = match visual_set.transparent {
            Some(visual) => visual,
            None => {
                log::warn!("Unable to find a transparent visual",);
                visual_set.inherit
            }
        };'''
replacement = "        let visual = visual_set.opaque.unwrap_or(visual_set.inherit);"
text = x11.read_text()
if text.count(original) != 1:
    raise SystemExit("Unexpected GPUI X11 visual selection. Review the GPUI patch first.")
x11.write_text(text.replace(original, replacement))

renderer = stage / "renderer"
source = renderer / "src/wgpu_context.rs"
text = source.read_text()
edits = [
    # Use device limits only where they are below wgpu's requested defaults.
    (".using_alignment(adapter.limits());",
     ".using_alignment(adapter.limits())\n            .or_worse_values_from(&adapter.limits());"),
    # Avoid unsupported Vulkan debug labels in this debug build. Keep validation.
    ("backends: wgpu::Backends::VULKAN | wgpu::Backends::GL,\n"
     "            flags: wgpu::InstanceFlags::default(),",
     "backends: if Self::raykoi_software() { wgpu::Backends::VULKAN } else { wgpu::Backends::VULKAN | wgpu::Backends::GL },\n"
     "            flags: wgpu::InstanceFlags::default() - wgpu::InstanceFlags::DEBUG,"),
    # Try every real GPU (including GL) before restarting on our private ICD.
    # A probe or an unpackaged developer build retains upstream CPU support.
    ("impl WgpuContext {", '''impl WgpuContext {
    fn raykoi_software() -> bool {
        std::env::var("RAYKOI_RENDERER").as_deref() == Ok("software")
    }
'''),
    ("if reject_software && info.device_type == wgpu::DeviceType::Cpu {", '''
            let cpu = info.device_type == wgpu::DeviceType::Cpu
                || ["llvmpipe", "lavapipe", "softpipe", "swiftshader"]
                    .iter().any(|s| info.name.to_ascii_lowercase().contains(s));
            let bundled = std::env::current_exe().ok()
                .and_then(|p| p.parent().map(|d| d.join("runtime/lavapipe/lvp_icd.x86_64.json")))
                .is_some_and(|path| path.is_file());
            if Self::raykoi_software() {
                if !cpu || info.backend != wgpu::Backend::Vulkan {
                    continue;
                }
            } else if (reject_software || bundled) && cpu {'''),
    ('log::info!(\n                        "Selected GPU (passed configuration test): {} ({:?})",',
     '''if cpu {
                        eprintln!("RAYKOI_RENDERER=software");
                    } else {
                        eprintln!("RAYKOI_RENDERER=hardware");
                    }
                    eprintln!("RAYKOI_ADAPTER={:?} {:?}", info.backend, info.name);
                    log::info!(
                        "Selected GPU (passed configuration test): {} ({:?})",'''),
]
for old, new in edits:
    if text.count(old) != 1:
        raise SystemExit("GPUI renderer source changed. Refusing an ambiguous edit.")
    text = text.replace(old, new)
source.write_text(text)

# Scope the retry signal to wgpu creation, including unwindable failures
# while creating the instance, surface, device, shaders or pipelines.
source = renderer / "src/wgpu_renderer.rs"
text = source.read_text()
begin = "        let window_handle = window\n            .window_handle()"
end = "            compositor_gpu,\n            atlas,\n        )\n    }"
start = text.index("    pub fn new<W>(")
stop = text.index("    pub fn new_from_canvas(", start)
prefix, text, suffix = text[:start], text[start:stop], text[stop:]
if text.count(begin) != 1 or text.count(end) != 1:
    raise SystemExit("GPUI window renderer initialization changed")
text = text.replace(begin, '''        let initialize = || -> anyhow::Result<Self> {
        if std::env::var("RAYKOI_TEST_FAIL_HARDWARE").as_deref() == Ok("1")
            && std::env::var("RAYKOI_RENDERER").as_deref() != Ok("software")
        {
            anyhow::bail!("simulated hardware initialization failure");
        }
''' + begin)
text = text.replace(end, end[:-1] + '''    };
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(initialize))
            .map_err(|_| anyhow::anyhow!("RAYKOI_GPU_INIT: graphics initialization panicked"))?
            .map_err(|error| anyhow::anyhow!("RAYKOI_GPU_INIT: {error:#}"))
    }''')
source.write_text(prefix + text + suffix)

copyfile("Cargo.lock", stage / "Cargo.lock")
root = next(p for p in meta["packages"] if p["id"] == meta["resolve"]["root"])
(stage / "Cargo.toml").write_text(Path("Cargo.toml").read_text() + """
[[bin]]
name = %s
path = %s

[patch.crates-io]
gpui_renderer_wgpu = { path = "renderer" }
gpui_platform_linux = { path = "platform" }
""" % (json.dumps(root["name"]), json.dumps(str(Path("src/main.rs").resolve()))))
PY
cargo build --offline --manifest-path "$stage/Cargo.toml" "$@"
if "$probe"; then
    exit 0
fi
out="$CARGO_TARGET_DIR/linux"
mkdir -p "$out"
strip --strip-unneeded -o "$out/raykoi" "$CARGO_TARGET_DIR/debug/raykoi"
install -m755 .runtime/linux/{xray,sing-box} "$out/"
install -m644 .runtime/assets/{geoip,geosite}{.dat,-cn.json} "$out/"
echo "Built $out/raykoi"
