//! Import node links from a text file or QR image.
use crate::subscription;
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{Cursor, Read},
    path::Path,
};

const LIMIT: u64 = 25 * 1024 * 1024;

pub fn read(path: &Path) -> Result<Vec<String>> {
    ensure!(path.is_file(), "请选择普通文件");
    let mut bytes = vec![];
    File::open(path)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= LIMIT as usize, "文件过大");
    if image::guess_format(&bytes).is_ok() {
        qr(&bytes)
    } else {
        subscription::parse_body(&bytes)
    }
}

pub fn qr(bytes: &[u8]) -> Result<Vec<String>> {
    ensure!(bytes.len() <= LIMIT as usize, "图片过大");
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().context("无法读取二维码图片")?.into_luma8();
    let mut img = rqrr::PreparedImage::prepare(image);
    let text = img
        .detect_grids()
        .into_iter()
        .take(64)
        .filter_map(|g| g.decode().ok().map(|(_, s)| s))
        .collect::<Vec<_>>()
        .join("\n");
    subscription::parse_body(text.as_bytes()).context("二维码中没有支持的节点")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_import_only_returns_node_links() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("nodes.txt");
        let link = "trojan://test@proxy.example:443?security=tls";
        std::fs::write(&path, link)?;
        assert_eq!(read(&path)?, [link]);
        std::fs::write(&path, b"RayKoi\x01\xff\x00")?;
        assert!(read(&path).is_err());
        Ok(())
    }

    #[test]
    fn qr_fixture() {
        if let Some(path) = std::env::var_os("RAYKOI_TEST_QR") {
            assert_eq!(read(Path::new(&path)).unwrap().len(), 1);
        }
    }
}
