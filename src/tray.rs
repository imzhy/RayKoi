//! Native tray callbacks only send requests. GPUI remains the sole owner of
//! window state, process lifecycle, and the user's proxy preferences.
use crate::i18n::tr;
use crate::icon::{SIDE, tray as icon};
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::Tray;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::Tray;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Show,
    #[cfg(windows)]
    AppearanceChanged,
    Quit,
}

fn menu_labels() -> [&'static str; 2] {
    [
        tr("打开 RayKoi", "Show RayKoi", "RayKoi を開く", "RayKoi 열기"),
        tr("退出 RayKoi", "Quit RayKoi", "RayKoi を終了", "RayKoi 종료"),
    ]
}

fn title(running: bool) -> &'static str {
    if running {
        tr(
            "RayKoi · 代理运行中",
            "RayKoi · Running",
            "RayKoi · プロキシ実行中",
            "RayKoi · 프록시 실행 중",
        )
    } else {
        tr(
            "RayKoi · 代理已停止",
            "RayKoi · Stopped",
            "RayKoi · プロキシ停止中",
            "RayKoi · 프록시 중지됨",
        )
    }
}
