//! One embedded source for the window, title bar and native tray.
use gpui_kit::RenderImage;
use image::{Frame, Pixel, RgbaImage, imageops};
use std::sync::{Arc, LazyLock};

pub static WINDOW: LazyLock<Arc<RgbaImage>> = LazyLock::new(|| {
    let png = include_bytes!("../assets/raykoi-256.png");
    Arc::new(
        image::load_from_memory(png)
            .expect("invalid embedded RayKoi icon")
            .into_rgba8(),
    )
});

pub const SIDE: usize = 32;
static SMALL: LazyLock<RgbaImage> = LazyLock::new(|| {
    imageops::resize(
        WINDOW.as_ref(),
        SIDE as u32,
        SIDE as u32,
        imageops::FilterType::Lanczos3,
    )
});

// GPUI's full-color image atlas uses BGRA. Prepare the first frame synchronously.
pub static TITLE: LazyLock<Arc<RenderImage>> = LazyLock::new(|| {
    let mut bgra = SMALL.clone();
    for pixel in bgra.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new([Frame::new(bgra)]))
});

// StatusNotifierItem expects ARGB in network byte order. Desaturate only the
// stopped state, leaving the running icon identical to the application mark.
pub fn tray(running: bool) -> Vec<u8> {
    let mut data = Vec::with_capacity(SIDE * SIDE * 4);
    for pixel in SMALL.pixels() {
        let [r, g, b, a] = pixel.0;
        if running {
            data.extend_from_slice(&[a, r, g, b]);
        } else {
            let [gray] = pixel.to_luma().0;
            data.extend_from_slice(&[a, gray, gray, gray]);
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_preserves_title_artwork_and_alpha() {
        let active = tray(true);
        let idle = tray(false);
        let title = TITLE.as_bytes(0).unwrap();
        assert_eq!(title.len(), SIDE * SIDE * 4);
        assert_eq!(active.len(), title.len());
        assert_eq!(idle.len(), title.len());
        assert_ne!(active, idle);
        for ((bgra, on), off) in title
            .chunks_exact(4)
            .zip(active.chunks_exact(4))
            .zip(idle.chunks_exact(4))
        {
            assert_eq!(on, [bgra[3], bgra[2], bgra[1], bgra[0]]);
            assert_eq!(off, [on[0], off[1], off[1], off[1]]);
        }
    }
}
