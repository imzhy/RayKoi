//! Single-writer, atomic per-user storage.
mod migrations;
mod purge;
mod settings;
pub(crate) use purge::uninstall;
pub use settings::SettingsConflict;

use crate::{catalog::Catalog, service::ProxyMode};
use anyhow::{Context, Result, ensure};
use std::{
    env,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const LIMIT: u64 = 24 * 1024 * 1024;

pub fn directory() -> Result<PathBuf> {
    #[cfg(windows)]
    let path = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .context("无法定位当前用户的本地数据目录")?
        .join("RayKoi");
    #[cfg(not(windows))]
    let path = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .context("无法定位用户配置目录")?
        .join("raykoi");
    ensure!(path.is_absolute(), "无法确定用户配置目录");
    Ok(path)
}

// A concurrently starting core can briefly inherit a copy of the file
// descriptor between fork and exec. Release the instance lock explicitly
// when the owner closes the profile, even if this copy is still open.
struct InstanceLock(File);

impl Drop for InstanceLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub struct Store {
    _lock: InstanceLock,
    file: PathBuf,
    // Compare the actual file, including edits to formatting, before replacing it.
    settings_bytes: Vec<u8>,
    pub data: Catalog,
}

fn stage(path: &Path, bytes: &[u8]) -> Result<NamedTempFile> {
    let mut staged = NamedTempFile::new_in(path.parent().unwrap())?;
    staged.write_all(bytes)?;
    staged.as_file().sync_all()?;
    Ok(staged)
}

pub fn lock(path: &Path) -> Result<File> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .context("无法创建配置锁文件")?;
    file.try_lock()
        .context("已有 RayKoi 实例正在使用此配置，请切换至原窗口或系统托盘")?;
    Ok(file)
}

impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
            let info = dir.symlink_metadata()?;
            // SAFETY: geteuid has no preconditions.
            ensure!(
                info.is_dir() && info.uid() == unsafe { libc::geteuid() },
                "配置目录所有者异常"
            );
            if info.mode() & 0o077 != 0 {
                fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
            }
        }
        #[cfg(windows)]
        fs::create_dir_all(dir)?;
        let guard = lock(&dir.join("instance.lock"))?;
        let (data, settings_bytes) = migrations::open(dir)?;
        Ok(Self {
            _lock: InstanceLock(guard),
            file: dir.join("profiles.v1"),
            settings_bytes,
            data,
        })
    }

    // Only a clean exit writes this one-shot record. It must not depend on
    // settings.json being unchanged, or ever replace a proxy recovery backup.
    pub fn save_proxy_mode(&self, mode: ProxyMode) -> Result<()> {
        let path = self.file.with_file_name("proxy-resume");
        let bytes: &[u8] = match mode {
            ProxyMode::Local => {
                return match fs::remove_file(path) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                    _ => Ok(()),
                };
            }
            ProxyMode::System => b"system",
            ProxyMode::Tun => b"tun",
        };
        stage(&path, bytes)?.persist(path)?;
        Ok(())
    }

    pub fn take_proxy_mode(&self, system_supported: bool) -> Result<ProxyMode> {
        let path = self.file.with_file_name("proxy-resume");
        let meta = match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(ProxyMode::Local),
            other => other?,
        };
        let mut bytes = Vec::new();
        if meta.is_file() && meta.len() <= 6 {
            File::open(&path)?.take(7).read_to_end(&mut bytes)?;
        }
        // Consume before startup, so a crash or rejected TUN authorization
        // does not repeat the request on the next launch.
        fs::remove_file(path)?;
        Ok(match bytes.as_slice() {
            b"system" if system_supported => ProxyMode::System,
            b"tun" => ProxyMode::Tun,
            _ => ProxyMode::Local,
        })
    }

    /// Publish in-memory changes only after committing the complete replacement.
    pub fn commit(&mut self, next: Catalog) -> Result<()> {
        next.verify()?;
        let bytes = migrations::profile_bytes(serde_json::to_vec(&next)?, true)?;
        let staged = stage(&self.file, &bytes)?;
        let settings = self.save_settings(&next)?;
        if let Err(error) = staged.persist(&self.file) {
            // Undo a settings change only if an editor has not intervened.
            if let Some(bytes) = &settings {
                self.replace_settings(bytes, &self.settings_bytes)
                    .context("保存节点失败，无法还原 settings.json，请重新加载设置")?;
            }
            return Err(error).context("保存节点失败，原文件已保留");
        }
        if let Some(bytes) = settings {
            self.settings_bytes = bytes;
        }
        self.data = next;
        Ok(())
    }
}

#[cfg(windows)]
pub(crate) fn protect(mut bytes: Vec<u8>, save: bool) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    ensure!(!bytes.is_empty(), "节点文件为空");
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into()?,
        pbData: bytes.as_mut_ptr(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: input remains valid for the synchronous call. On success Windows
    // owns a LocalAlloc buffer, which we copy and release exactly once.
    unsafe {
        let ok = if save {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        ensure!(
            ok != 0 && !output.pbData.is_null(),
            "Windows 无法保护或读取节点，请检查登录帐户及本地配置"
        );
        let out = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_exit_resumes_once_without_rewriting_preferences() -> Result<()> {
        use ProxyMode::*;
        let dir = tempfile::tempdir()?;
        let settings = dir.path().join("settings.json");
        let store = Store::open(dir.path())?;
        assert_eq!(store.take_proxy_mode(true)?, Local);
        fs::write(&settings, r#"{"theme":"light"}"#)?;
        store.save_proxy_mode(System)?;
        assert_eq!(fs::read_to_string(&settings)?, r#"{"theme":"light"}"#);
        drop(store);
        let store = Store::open(dir.path())?;
        assert_eq!(store.take_proxy_mode(true)?, System);
        assert_eq!(store.take_proxy_mode(true)?, Local);
        store.save_proxy_mode(Tun)?;
        assert_eq!(store.take_proxy_mode(false)?, Tun);
        assert_eq!(store.take_proxy_mode(true)?, Local);
        store.save_proxy_mode(System)?;
        assert_eq!(store.take_proxy_mode(false)?, Local);
        store.save_proxy_mode(Tun)?;
        store.save_proxy_mode(Local)?;
        assert_eq!(store.take_proxy_mode(true)?, Local);
        fs::write(dir.path().join("proxy-resume"), b"tun-bad")?;
        assert_eq!(store.take_proxy_mode(true)?, Local);
        Ok(())
    }

    #[test]
    fn persists_and_rejects_invalid_changes() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut store = Store::open(temp.path())?;
        assert!(Store::open(temp.path()).is_err());
        let mut next = Catalog::default();
        next.manual(vec!["vless://00112233-4455-4677-8899-aabbccddeeff@a.example:443?type=ws&security=tls#Example".into()]);
        next.auto_refresh = true;
        store.commit(next.clone())?;
        #[cfg(windows)]
        assert!(!String::from_utf8_lossy(&fs::read(&store.file)?).contains("00112233"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&store.file)?.permissions().mode() & 0o077, 0);
        }
        next.selected = None;
        assert!(store.commit(next).is_err());
        // Simulate a forked child still holding this file until exec.
        #[cfg(unix)]
        let _inherited = store._lock.0.try_clone()?;
        drop(store);
        let db = Store::open(temp.path())?.data;
        assert!(db.auto_refresh);
        assert_eq!(db.current().unwrap().node().name, "Example");
        Ok(())
    }

    #[test]
    fn does_not_overwrite_corrupted_data() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("profiles.v1");
        fs::write(&file, b"bad")?;
        assert!(Store::open(temp.path()).is_err());
        assert_eq!(fs::read(file)?, b"bad");
        Ok(())
    }
}
