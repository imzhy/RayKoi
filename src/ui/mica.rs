//! Windows owns the wallpaper sampling and updates it as the window moves.
use gpui_kit::{Window, WindowBackgroundAppearance};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::ptr::{from_mut, from_ref, null_mut};
use windows_sys::{
    Win32::{
        Foundation::HWND,
        Graphics::Dwm::*,
        System::{Power::*, Registry::*},
        UI::{Accessibility::*, WindowsAndMessaging::*},
    },
    w,
};

const DWORD_SIZE: u32 = size_of::<u32>() as u32;

fn effects_enabled() -> bool {
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    let mut power = SYSTEM_POWER_STATUS::default();
    let mut transparency = 1u32;
    let mut len = DWORD_SIZE;
    unsafe {
        if GetSystemMetrics(SM_REMOTESESSION) != 0
            || SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                contrast.cbSize,
                from_mut(&mut contrast).cast(),
                0,
            ) == 0
            || contrast.dwFlags & HCF_HIGHCONTRASTON != 0
            || (GetSystemPowerStatus(&mut power) != 0 && power.SystemStatusFlag == 1)
        {
            return false;
        }
        // Windows enables transparency by default if the preference is absent.
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            null_mut(),
            from_mut(&mut transparency).cast(),
            &mut len,
        );
    }
    transparency != 0
}

fn set(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE, value: i32) -> bool {
    unsafe {
        DwmSetWindowAttribute(hwnd, attribute as u32, from_ref(&value).cast(), DWORD_SIZE) >= 0
    }
}

pub(super) fn apply(window: &Window, dark: bool) -> bool {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return false;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return false;
    };
    let hwnd = handle.hwnd.get() as HWND;
    // GPUI sets this flag only for a premultiplied DirectComposition swap chain.
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    if style & WS_EX_NOREDIRECTIONBITMAP == 0 {
        return false;
    }
    if effects_enabled() && set(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, i32::from(dark)) {
        window.set_background_appearance(WindowBackgroundAppearance::MicaBackdrop);
        // GPUI's setter discards the HRESULT. Only reveal a confirmed backdrop.
        let mut kind = DWMSBT_NONE;
        let result = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE as u32,
                from_mut(&mut kind).cast(),
                DWORD_SIZE,
            )
        };
        if result >= 0 && kind == DWMSBT_MAINWINDOW {
            return true;
        }
    }
    set(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_NONE);
    window.set_background_appearance(WindowBackgroundAppearance::Opaque);
    false
}
