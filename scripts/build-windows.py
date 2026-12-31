"""Build the locked Windows app with the RayKoi GPUI D3D11/WARP patch."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess


ROOT = Path(__file__).resolve().parent.parent
CRATE = "gpui_renderer_d3d11"
VERSION = "0.3.0"
CHECKSUM = "45d177a9bb51b2ce8ec40209b89bee463d9571e4cb6844546ee8455512e07447"


def replace(text, old, new):
    if text.count(old) != 1:
        raise SystemExit(f"Unexpected {CRATE} source or lockfile. Review the WARP patch: {old}")
    return text.replace(old, new)


def patch_renderer(src):
    shutil.copyfile(ROOT / "scripts/windows-warp.rs", src / "raykoi_warp.rs")
    manifest = src.parent / "Cargo.toml"
    manifest.write_text(replace(manifest.read_text(encoding="utf-8"), '"Win32_Foundation",',
                                '"Win32_Foundation", "Win32_System_SystemInformation", "Wdk_System_SystemServices",'),
                        encoding="utf-8")

    # GPUI only calls methods through IDXGIFactory2. Requesting IDXGIFactory6
    # would prevent the device from being created on early Windows 10 builds.
    for filename in ("directx_devices.rs", "directx_renderer.rs"):
        path = src / filename
        text = path.read_text(encoding="utf-8").replace("IDXGIFactory6", "IDXGIFactory2")
        if filename == "directx_devices.rs":
            # Don't accept the Basic Render Driver as a GPU before considering
            # all hardware adapters. Explicit WARP selection follows enumeration.
            text = replace(text, "        if let Ok(desc) = unsafe { adapter.GetDesc1() } {", """
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else { continue };
        if desc.Flags & windows::Win32::Graphics::Dxgi::DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        {""")
        else:
            # Recovery drops the composition object before rebuilding it. Keep
            # the HWND's original mode even when the first recovery attempt fails.
            text = replace(text, "    skip_draws: bool,",
                           "    disable_direct_composition: bool,\n    skip_draws: bool,\n    reported_present: bool,")
            text = replace(text, "            skip_draws: false,",
                           "            disable_direct_composition,\n            skip_draws: false,\n            reported_present: false,")
            text = replace(text, "let disable_direct_composition = self.direct_composition.is_none();",
                           "let disable_direct_composition = self.disable_direct_composition;")
            # Only count a real, non-placeholder frame after Present returns
            # S_OK. DXGI_STATUS_OCCLUDED also satisfies HRESULT::is_ok().
            text = replace(text, "        self.skip_draws = true;", "        self.skip_draws = true;\n        self.reported_present = false;")
            text = replace(text, '        result.ok().context("Presenting swap chain failed")',
                           '''        if !self.reported_present && result.0 == 0 && self.width > 1 && self.height > 1 {
            use std::io::Write as _;
            self.reported_present = true;
            let _ = writeln!(std::io::stderr(), "RAYKOI_RENDERER_PRESENTED=1");
        }
        result.ok().context("Presenting swap chain failed")''')
            # A failed present is not always accompanied by GetDeviceRemovedReason.
            # Route it through the same frame-thread recovery as a failed resize.
            text = replace(text, "        self.render(scene, background_appearance)?;\n        self.present()",
                           """        let result = self.render(scene, background_appearance)
            .and_then(|_| self.present());
        if result.is_err() {
            self.invalidate_devices.store(true, Ordering::Release);
        }
        result""")
        path.write_text(text, encoding="utf-8")

    path = src / f"{CRATE}.rs"
    text = path.read_text(encoding="utf-8")
    # The session is cloned by the frame thread before the first window opens.
    # Its monitor and the window thread must observe the same replacement device.
    edits = [
        ("mod directx_renderer;", "mod directx_renderer;\nmod raykoi_warp;"),
        ("devices: DirectXDevices,", "devices: Arc<parking_lot::Mutex<DirectXDevices>>,"),
        # The HWND style must agree with the swap chain, including on retry.
        ("    disable_direct_composition: bool,", "    disable_direct_composition: Arc<AtomicBool>,"),
        ("!self.disable_direct_composition", "!self.disable_direct_composition.load(Ordering::Acquire)"),
        ('''devices: DirectXDevices::new().context("Creating DirectX devices")?,
            disable_direct_composition,''',
         '''devices: Arc::new(parking_lot::Mutex::new(DirectXDevices::select()?)),
            disable_direct_composition: Arc::new(AtomicBool::new(
                disable_direct_composition || !raykoi_warp::supports_mica()
            )),'''),
        ('''D3D11Renderer::new(
            hwnd,
            &self.devices,
            self.disable_direct_composition,
            font_params,
            self.invalidate_devices.clone(),
        )''', "self.open_window_renderer(hwnd, font_params)"),
        ("renderer.handle_device_lost(&self.devices)", """let devices = self.devices.lock().clone();
        renderer.handle_device_lost(&devices)?;
        devices.report();
        Ok(())"""),
        ("let mut graphics = self.clone();", "let graphics = self.clone();"),
        ("let device_lost = unsafe { graphics.devices.device.GetDeviceRemovedReason() };",
         """let invalidated = graphics.invalidate_devices.swap(false, Ordering::Acquire);
            let device_lost = unsafe { graphics.devices.lock().device.GetDeviceRemovedReason() };"""),
        ("else if !graphics.invalidate_devices.swap(false, Ordering::Acquire) {", "else if !invalidated {"),
        ('''graphics.devices = try_to_recover_from_device_lost(|| {
                DirectXDevices::new()
                    .context("Failed to recreate new DirectX devices after device lost")
            })?;''', "graphics.replace_lost_device()?;"),
    ]
    for old, new in edits:
        text = replace(text, old, new)
    path.write_text(text, encoding="utf-8")


def stage_build(stage, target):
    meta = json.loads(subprocess.check_output([
        "cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target,
    ]))
    packages = [p for p in meta["packages"] if p["name"] == CRATE]
    if len(packages) != 1 or packages[0]["version"] != VERSION:
        raise SystemExit(f"Review the RayKoi WARP patch before updating {CRATE}.")
    # Only this package changes provenance. Retain the resolved versions of
    # every dependency and enforce the resulting lock during compilation.
    registry = f'''name = "{CRATE}"
version = "{VERSION}"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "{CHECKSUM}"'''
    lock = replace((ROOT / "Cargo.lock").read_text(encoding="utf-8"),
                   registry, f'name = "{CRATE}"\nversion = "{VERSION}"')
    renderer = stage / "renderer"
    shutil.copytree(Path(packages[0]["manifest_path"]).parent, renderer, dirs_exist_ok=True)
    patch_renderer(renderer / "src")
    # Cargo resolves the build script and its resources relative to the staged manifest.
    (stage / "assets").mkdir(exist_ok=True)
    for rel in ("build.rs", "assets/raykoi.rc", "assets/raykoi.ico"):
        shutil.copy2(ROOT / rel, stage / rel)
    (stage / "Cargo.lock").write_text(lock, encoding="utf-8")
    manifest = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    (stage / "Cargo.toml").write_text(manifest + f"""
[[bin]]
name = "raykoi"
path = {json.dumps(str(ROOT / 'src/main.rs'), ensure_ascii=False)}

[patch.crates-io]
{CRATE} = {{ path = "renderer" }}
""", encoding="utf-8")


def check_shaders(directory):
    for module in ("quad", "opaque_quad", "shadow", "path_tile", "underline",
                   "monochrome_sprite", "subpixel_sprite", "polychrome_sprite"):
        for stage in ("vs", "ps"):
            shader = directory / f"{module}_{stage}.cso"
            if not shader.is_file() or not shader.read_bytes().startswith(b"DXBC"):
                raise SystemExit(f"Missing or invalid D3D11 shader: {shader}. Run scripts/compile-shaders.ps1.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--msvc", action="store_true", help="Build natively on Windows with the Windows SDK")
    parser.add_argument("--jobs", "-j", type=int)
    parser.add_argument("--release", action="store_true")
    args = parser.parse_args()
    os.chdir(ROOT)
    target = "x86_64-pc-windows-" + ("msvc" if args.msvc else "gnu")
    if not args.msvc or os.environ.get("GPUI_SHADERS_DIR"):
        shaders = Path(os.environ.get("GPUI_SHADERS_DIR", ROOT / ".runtime/shaders")).resolve()
        check_shaders(shaders)
        os.environ["GPUI_SHADERS_DIR"] = str(shaders)
    output = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    os.environ["CARGO_TARGET_DIR"] = str(output)
    stage = output / "gpui-windows"
    stage_build(stage, target)
    cmd = ["cargo", "build", "--locked", "--manifest-path", str(stage / "Cargo.toml"), "--target", target]
    if args.jobs is not None:
        cmd += ["--jobs", str(args.jobs)]
    if args.release:
        cmd.append("--release")
    subprocess.run(cmd, check=True)
    binary = output / target / ("release" if args.release else "debug") / "raykoi.exe"
    if not args.msvc:
        stripped = binary.with_name("raykoi-stripped.exe")
        subprocess.run(["x86_64-w64-mingw32-strip", "--strip-unneeded", "-o", stripped, binary], check=True)
        binary = stripped
    print(binary)


if __name__ == "__main__":
    main()
