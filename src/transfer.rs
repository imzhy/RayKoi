//! Portable, authenticated, password-encrypted backups. Only import typed catalogs.
use crate::{catalog::Catalog, subscription};
use anyhow::{Context, Result, ensure};
use ring::{
    aead, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    fs::File,
    io::{Cursor, Read, Write},
    num::NonZeroU32,
    path::Path,
};
use tempfile::NamedTempFile;

const MAGIC: &[u8] = b"RayKoi\x01";
const LIMIT: u64 = 25 * 1024 * 1024;
pub enum Import {
    Links(Vec<String>),
    Backup(Box<Catalog>),
    Saved,
}
fn key(password: &str, salt: &[u8]) -> Result<aead::LessSafeKey> {
    ensure!(
        (10..=256).contains(&password.chars().count()),
        "备份密码长度应为 10 到 256 个字符"
    );
    let mut bytes = [0; 32];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(600_000).unwrap(),
        salt,
        password.as_bytes(),
        &mut bytes,
    );
    let key = aead::UnboundKey::new(&aead::AES_256_GCM, &bytes)
        .ok()
        .context("无法创建备份密钥")?;
    Ok(aead::LessSafeKey::new(key))
}
pub fn save(path: &Path, password: &str, data: &Catalog) -> Result<Import> {
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 12];
    let rng = SystemRandom::new();
    rng.fill(&mut salt)
        .and_then(|_| rng.fill(&mut nonce))
        .ok()
        .context("无法获取安全随机数")?;
    let mut bytes = serde_json::to_vec(data)?;
    key(password, &salt)?
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(MAGIC),
            &mut bytes,
        )
        .ok()
        .context("无法加密配置")?;
    let mut temp = NamedTempFile::new_in(path.parent().context("路径无效")?)?;
    for part in [MAGIC, &salt[..], &nonce[..], &bytes[..]] {
        temp.write_all(part)?;
    }
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path)
        .map_err(|_| anyhow::anyhow!("无法保存，请选择不存在的新文件名"))?;
    Ok(Import::Saved)
}
pub fn read(path: &Path, password: &str) -> Result<Import> {
    ensure!(path.is_file(), "请选择普通文件");
    let mut bytes = vec![];
    File::open(path)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= LIMIT as usize, "文件过大");
    if !bytes.starts_with(MAGIC) {
        return if image::guess_format(&bytes).is_ok() {
            qr(&bytes)
        } else {
            Ok(Import::Links(subscription::parse_body(&bytes)?))
        };
    }
    let body = &mut bytes[MAGIC.len()..];
    ensure!(body.len() >= 44, "备份文件不完整");
    let (salt, rest) = body.split_at_mut(16);
    let (nonce, payload) = rest.split_at_mut(12);
    let raw = key(password, salt)?
        .open_in_place(
            aead::Nonce::assume_unique_for_key(nonce.try_into().unwrap()),
            aead::Aad::from(MAGIC),
            payload,
        )
        .ok()
        .context("备份密码不正确或文件已损坏")?;
    let mut data: Catalog = serde_json::from_slice(raw).context("无效备份")?;
    data.verify()?;
    data.auto_proxy = false;
    data.auto_refresh = false;
    data.minimize = false;
    Ok(Import::Backup(Box::new(data)))
}
pub fn qr(bytes: &[u8]) -> Result<Import> {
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
    Ok(Import::Links(
        subscription::parse_body(text.as_bytes()).context("二维码中没有支持的节点")?,
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encrypted_roundtrip() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("backup.raykoi");
        let mut data = Catalog::default();
        data.auto_proxy = true;
        data.auto_refresh = true;
        data.manual(vec![
            "trojan://sensitive@proxy.example:443?security=tls".into(),
        ]);
        let pw = "example-password";
        save(&path, pw, &data)?;
        let mut bytes = std::fs::read(&path)?;
        assert!(bytes.starts_with(b"RayKoi\x01"));
        assert!(!String::from_utf8_lossy(&bytes).contains("sensitive"));
        let Import::Backup(restored) = read(&path, pw)? else {
            panic!()
        };
        assert!(!restored.auto_proxy && !restored.auto_refresh);
        assert_eq!(restored.nodes[0].link, data.nodes[0].link);
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(&path, bytes)?;
        assert!(read(&path, pw).is_err());
        Ok(())
    }

    #[test]
    fn qr_fixture() {
        if let Some(path) = std::env::var_os("RAYKOI_TEST_QR") {
            assert!(
                matches!(read(Path::new(&path),"").unwrap(),Import::Links(links) if links.len()==1)
            );
        }
    }
}
