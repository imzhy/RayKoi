//! Opt-in, per-user login launch. Only the GUI executable is registered.
//! Treat a different path, command line or edited desktop entry as a conflict.
use anyhow::{Context, Result, ensure};

const CONFLICT: &str = "已存在其他 RayKoi 登录启动项，请先检查原启动项，未作改动";

pub fn enabled() -> bool {
    platform::apply(None).unwrap_or(false)
}

pub fn set(enabled: bool) -> Result<()> {
    platform::apply(Some(enabled)).map(|_| ())
}

#[cfg(target_os = "linux")]
pub(crate) fn remove_installed(exe: &std::path::Path) -> Result<()> {
    platform::apply_for(exe, Some(false)).map(|_| ())
}

#[cfg(not(windows))]
mod platform {
    use super::*;
    use std::{
        env, fs,
        io::{ErrorKind, Write},
        os::unix::fs::{DirBuilderExt, MetadataExt},
        path::{Path, PathBuf},
    };

    fn executable() -> Result<PathBuf> {
        let exe = env::current_exe().context("无法确定 RayKoi 路径")?;
        // An AppImage's mounted directory is temporary. Ignore an unrelated
        // parent application's inherited AppImage environment.
        if let Some(image) = env::var_os("APPIMAGE").map(PathBuf::from)
            && env::var_os("APPDIR").is_none_or(|dir| exe.starts_with(dir))
        {
            ensure!(
                image.is_absolute() && image.is_file(),
                "无法确定 AppImage 路径"
            );
            return Ok(image);
        }
        Ok(exe)
    }

    fn desktop(exe: &Path) -> Result<String> {
        let path = exe.to_str().context("登录启动路径必须是 UTF-8")?;
        ensure!(
            exe.is_absolute() && !path.contains('=') && !path.chars().any(char::is_control),
            "登录启动路径需要为绝对路径，且不能包含等号或控制字符"
        );
        // Desktop Entry parses string escapes before unquoting Exec. Each
        // backslash needed by the Exec parser is therefore escaped twice.
        let mut escaped = String::new();
        for ch in path.chars() {
            match ch {
                '\\' => escaped.push_str(r"\\\\"),
                '"' | '\x60' | '$' => {
                    escaped.push_str(r"\\");
                    escaped.push(ch);
                }
                '%' => escaped.push_str("%%"),
                _ => escaped.push(ch),
            }
        }
        Ok(format!(
            "[Desktop Entry]\nType=Application\nName=RayKoi\nExec=\"{escaped}\"\nTerminal=false\nX-RayKoi-Autostart=1\n"
        ))
    }

    pub(super) fn apply(want: Option<bool>) -> Result<bool> {
        apply_for(&executable()?, want)
    }

    pub(super) fn apply_for(exe: &Path, want: Option<bool>) -> Result<bool> {
        let path = crate::store::directory()?
            .with_file_name("autostart")
            .join("raykoi.desktop");
        update(&path, &desktop(exe)?, want)
    }

    fn update(path: &Path, content: &str, want: Option<bool>) -> Result<bool> {
        let exists = match path.symlink_metadata() {
            Ok(meta) => {
                // SAFETY: geteuid has no preconditions.
                let uid = unsafe { libc::geteuid() };
                ensure!(
                    meta.is_file()
                        && meta.uid() == uid
                        && meta.len() == content.len() as u64
                        && fs::read(path)? == content.as_bytes(),
                    "{CONFLICT}"
                );
                true
            }
            Err(e) if e.kind() == ErrorKind::NotFound => false,
            Err(e) => return Err(e).context("无法读取登录启动项"),
        };
        match want {
            Some(true) if !exists => {
                let dir = path.parent().context("无法确定登录启动目录")?;
                fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(dir)
                    .context("无法创建登录启动目录")?;
                let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
                tmp.write_all(content.as_bytes())?;
                tmp.as_file().sync_all()?;
                tmp.persist_noclobber(path).context("无法创建登录启动项")?;
            }
            Some(false) if exists => fs::remove_file(path).context("无法删除登录启动项")?,
            _ => (),
        }
        Ok(want.unwrap_or(exists))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn desktop_escapes_fields_and_special_characters() {
            let data = desktop(Path::new("/tmp/目录 A%u/$x\"\\\x60")).unwrap();
            let line = data.lines().find(|line| line.starts_with("Exec=")).unwrap();
            assert_eq!(line, "Exec=\"/tmp/目录 A%%u/\\\\$x\\\\\"\\\\\\\\\\\\\x60\"");
            for invalid in ["/tmp/a\nHidden=true", "/tmp/a=b", "relative/path"] {
                assert!(desktop(Path::new(invalid)).is_err());
            }
        }

        #[test]
        fn creates_only_our_own_private_entry() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("autostart/raykoi.desktop");
            let content = desktop(Path::new("/opt/RayKoi/raykoi")).unwrap();
            assert!(!update(&path, &content, None).unwrap());
            assert!(!path.parent().unwrap().exists());
            for _ in 0..2 {
                assert!(update(&path, &content, Some(true)).unwrap());
                assert!(update(&path, &content, None).unwrap());
            }
            assert!(!update(&path, &content, Some(false)).unwrap());
            assert!(!path.exists());

            fs::write(&path, "another program").unwrap();
            assert!(update(&path, &content, Some(true)).is_err());
            assert!(update(&path, &content, Some(false)).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), "another program");
            let link = dir.path().join("link.desktop");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert!(update(&link, "another program", Some(false)).is_err());
            assert!(link.is_symlink());
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::{env, io, mem::size_of_val, os::windows::ffi::OsStrExt, path::Path, ptr};
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS},
        System::Registry::*,
    };

    const RUN: *const u16 = windows_sys::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    const NAME: *const u16 = windows_sys::w!("RayKoi");
    const MAX_COMMAND: usize = 260;

    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: owned handle from the successful open or create call.
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }

    fn check(status: u32) -> io::Result<()> {
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(status as i32))
        }
    }

    fn command(path: &Path) -> Result<Vec<u16>> {
        let mut value = vec![b'"' as u16];
        value.extend(path.as_os_str().encode_wide());
        ensure!(
            path.is_absolute() && !value[1..].contains(&0) && !value[1..].contains(&(b'"' as u16)),
            "无效的 RayKoi 程序路径"
        );
        value.push(b'"' as u16);
        ensure!(
            value.len() <= MAX_COMMAND,
            "登录启动路径过长，请将 RayKoi 移到更短的路径"
        );
        value.push(0);
        Ok(value)
    }

    fn open(want: Option<bool>) -> Result<Option<Key>> {
        let mut key = ptr::null_mut();
        let access = KEY_QUERY_VALUE | if want.is_some() { KEY_SET_VALUE } else { 0 };
        // SAFETY: RUN is a NUL-terminated literal. The key out pointer is live.
        // Only explicit opt-in can create a previously missing Run key.
        let result = unsafe {
            if want == Some(true) {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    RUN,
                    0,
                    ptr::null_mut(),
                    0,
                    access,
                    ptr::null(),
                    &mut key,
                    ptr::null_mut(),
                )
            } else {
                RegOpenKeyExW(HKEY_CURRENT_USER, RUN, 0, access, &mut key)
            }
        };
        if result == ERROR_FILE_NOT_FOUND && want != Some(true) {
            return Ok(None);
        }
        check(result).context("无法打开当前用户的登录启动项")?;
        Ok(Some(Key(key)))
    }

    fn matches_ours(kind: u32, bytes: u32, value: &[u16], expected: &[u16]) -> bool {
        kind == REG_SZ && bytes as usize == size_of_val(expected) && value.starts_with(expected)
    }

    pub(super) fn apply(want: Option<bool>) -> Result<bool> {
        let expected = command(&env::current_exe().context("无法确定 RayKoi 路径")?)?;
        let Some(key) = open(want)? else {
            return Ok(false);
        };
        let mut value = [0u16; MAX_COMMAND + 1];
        let mut bytes = size_of_val(&value) as u32;
        let mut kind = 0;
        // SAFETY: the data buffer holds exactly the advertised number of bytes.
        // Check length and type before using its contents, including the NUL.
        let result = unsafe {
            RegQueryValueExW(
                key.0,
                NAME,
                ptr::null_mut(),
                &mut kind,
                value.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        let exists = result != ERROR_FILE_NOT_FOUND;
        if exists {
            ensure!(result != ERROR_MORE_DATA, "{CONFLICT}");
            check(result).context("无法读取登录启动项")?;
            ensure!(matches_ours(kind, bytes, &value, &expected), "{CONFLICT}");
        }
        // SAFETY: key is held open. NAME and expected are NUL-terminated;
        // expected remains live for the entire call, including the terminator.
        let result = unsafe {
            match want {
                Some(true) if !exists => RegSetValueExW(
                    key.0,
                    NAME,
                    0,
                    REG_SZ,
                    expected.as_ptr().cast(),
                    size_of_val(expected.as_slice()) as u32,
                ),
                Some(false) if exists => RegDeleteValueW(key.0, NAME),
                _ => return Ok(exists),
            }
        };
        check(result).context("无法更改登录启动项")?;
        Ok(!exists)
    }

    #[cfg(test)]
    #[test]
    fn command_is_quoted_and_foreign_values_are_preserved() {
        let exe = Path::new(r"C:\程序 Files\RayKoi\raykoi.exe");
        let cmd = command(exe).unwrap();
        assert_eq!(
            String::from_utf16(&cmd).unwrap(),
            "\"C:\\程序 Files\\RayKoi\\raykoi.exe\"\0"
        );
        let bytes = size_of_val(cmd.as_slice()) as u32;
        assert!(matches_ours(REG_SZ, bytes, &cmd, &cmd));
        assert!(!matches_ours(REG_EXPAND_SZ, bytes, &cmd, &cmd));
        assert!(!matches_ours(REG_SZ, bytes - 2, &cmd, &cmd));
        let other = command(Path::new(r"C:\other\raykoi.exe")).unwrap();
        assert!(!matches_ours(REG_SZ, bytes, &other, &cmd));
        assert!(command(Path::new("relative.exe")).is_err());
        assert!(command(Path::new(&format!("C:\\{}", "x".repeat(260)))).is_err());
    }
}
