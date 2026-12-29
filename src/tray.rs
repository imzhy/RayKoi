//! Native tray callbacks only send requests. GPUI remains the sole owner of
//! window state, process lifecycle, and the user's proxy preferences.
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
    Start,
    Stop,
    Quit,
}

static EN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn language(english: bool) {
    EN.store(english, std::sync::atomic::Ordering::Relaxed);
}
pub fn english() -> bool {
    EN.load(std::sync::atomic::Ordering::Relaxed)
}
pub fn tr<'a>(cn: &'a str, en: &'a str) -> &'a str {
    if english() { en } else { cn }
}

fn title(running: bool) -> &'static str {
    if running {
        tr("RayKoi · 代理运行中", "RayKoi · Running")
    } else {
        tr("RayKoi · 代理已停止", "RayKoi · Stopped")
    }
}

// Shared 32 px mark in ARGB network byte order. The tray has no external
// image files, so it still works when the portable folder is moved.
const SIDE: usize = 32;

// Same mark as scripts/installers.py. Rotate the fish up towards the right.
fn koi(x: f32, y: f32) -> bool {
    let u = 0.8 * x - 0.6 * y;
    let v = 0.6 * x + 0.8 * y;
    let eye = (u - 6.0).powi(2) + (v + 1.0).powi(2) < 1.4 * 1.4;
    let body = ((u - 2.0) / 9.5).powi(2) + (v / 5.8).powi(2) <= 1.0;
    let tail =
        (-12.0..=-5.0).contains(&u) && v.abs() < -0.8 * u - 3.6 && v.abs() > -1.6 * (u + 9.0);
    let fin = ((u + 2.0) / 2.4).powi(2) + ((v + 5.0) / 2.5).powi(2) <= 1.0;
    (body || tail || fin) && !eye
}

fn icon(running: bool) -> Vec<u8> {
    let background = if running {
        [255, 0, 144, 119]
    } else {
        [255, 85, 103, 124]
    };
    let mut data = Vec::with_capacity(SIDE * SIDE * 4);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let dx = (2 * x).abs_diff(SIDE - 1);
            let dy = (2 * y).abs_diff(SIDE - 1);
            let pixel = if dx.saturating_sub(14).pow(2) + dy.saturating_sub(14).pow(2) > 17 * 17 {
                [0; 4]
            } else if koi(x as f32 - 15.5, y as f32 - 15.5) {
                [255; 4]
            } else {
                background
            };
            data.extend_from_slice(&pixel);
        }
    }
    data
}
