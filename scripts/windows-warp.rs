// RayKoi additions to gpui_renderer_d3d11 0.3.0. The build script installs this
// module in a private copy of the crate. Never load a WARP DLL from the package.
use super::{D3D11Renderer, D3D11Session, DirectXDevices, FontRenderingParams};
use anyhow::{Context, Result};
use std::io::Write;
use std::sync::atomic::Ordering;
use windows::{
    Win32::{
        Foundation::{HMODULE, HWND},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_WARP,
            Direct3D11::{D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice},
            Dxgi::{DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIDevice},
        },
    },
    core::Interface,
};

// Keep the original opaque HWND path on systems without DWMWA_SYSTEMBACKDROP_TYPE.
pub(super) fn supports_mica() -> bool {
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
    use windows::Wdk::System::SystemServices::RtlGetVersion;
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    unsafe { RtlGetVersion(&mut version).is_ok() && version.dwBuildNumber >= 22621 }
}

fn fallback(reason: &str) {
    // A GUI launch normally has no stderr. Diagnostics must never block startup.
    let _ = writeln!(std::io::stderr(), "RAYKOI_RENDERER_FALLBACK={reason}");
}

impl DirectXDevices {
    pub(super) fn select() -> Result<Self> {
        if std::env::var("RAYKOI_RENDERER").as_deref() == Ok("software") {
            return Self::warp();
        }
        let hardware = if std::env::var("RAYKOI_TEST_FAIL_HARDWARE").as_deref() == Ok("1") {
            Err(anyhow::anyhow!("simulated hardware device failure"))
        } else {
            Self::new()
        };
        hardware.or_else(|error| {
            log::warn!("Hardware D3D11 unavailable: {error:#}");
            fallback("device");
            Self::warp()
        })
    }

    pub(super) fn warp() -> Result<Self> {
        let mut device = None;
        let mut context = None;
        // The runtime selects the built-in software rasterizer. Use its own
        // adapter and factory so the swap chain and diagnostics agree.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .context("Creating Windows WARP device")?;
            let device = device.context("Missing WARP device")?;
            let adapter = device.cast::<IDXGIDevice>()?.GetAdapter()?;
            Ok(Self {
                adapter: adapter.cast()?,
                dxgi_factory: adapter.GetParent()?,
                device,
                device_context: context.context("Missing WARP context")?,
            })
        }
    }

    fn software(&self) -> bool {
        unsafe { self.adapter.GetDesc1() }
            .is_ok_and(|desc| desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0)
    }

    pub(super) fn report(&self) {
        let name = if self.software() { "software" } else { "hardware" };
        let _ = writeln!(std::io::stderr(), "RAYKOI_RENDERER={name}");
    }
}

impl D3D11Session {
    pub(super) fn open_window_renderer(
        &self,
        hwnd: HWND,
        font_params: FontRenderingParams,
    ) -> Result<D3D11Renderer> {
        // Do not hold a mutex across potentially reentrant window/DXGI calls.
        let mut devices = self.devices.lock().clone();
        let composition = self.uses_direct_composition();
        let create = |devices: &DirectXDevices| {
            if composition && std::env::var("RAYKOI_TEST_FAIL_COMPOSITION").as_deref() == Ok("1") {
                anyhow::bail!("simulated DirectComposition failure");
            }
            D3D11Renderer::new(
                hwnd,
                devices,
                !composition,
                font_params,
                self.invalidate_devices.clone(),
            )
        };
        let renderer = match create(&devices) {
            Err(error) if composition => {
                // WS_EX_NOREDIRECTIONBITMAP was set before WM_NCCREATE. Retry
                // with a new HWND before giving up on the current adapter.
                self.disable_direct_composition.store(true, Ordering::Release);
                return Err(error.context("RAYKOI_DCOMP_INIT"));
            }
            Err(error) if !devices.software() => {
                // The GPU can pass feature checks yet fail creating buffers,
                // shaders or the window swap chain. Retry exactly once on WARP.
                log::warn!("Hardware renderer unavailable: {error:#}");
                fallback("renderer");
                devices = DirectXDevices::warp()?;
                let renderer = create(&devices).context("Creating WARP renderer")?;
                *self.devices.lock() = devices.clone();
                renderer
            }
            other => other?,
        };
        devices.report();
        Ok(renderer)
    }

    pub(super) fn replace_lost_device(&self) -> Result<()> {
        if !self.devices.lock().software() {
            fallback("device-lost");
        }
        let devices = super::try_to_recover_from_device_lost(DirectXDevices::warp)?;
        *self.devices.lock() = devices;
        Ok(())
    }
}
