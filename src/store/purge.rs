//! Explicit per-user uninstall cleanup. Never recurse into arbitrary subtrees.
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

const LOCAL_FILES: &[&str] = &[
    "profiles.v1",
    "settings.json",
    "proxy-resume",
    "schema-history.json",
    "schema-pending.json",
    "traffic.v1.json",
    "traffic.v2.json",
];

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(unix)]
    {
        meta.is_symlink()
    }
}

// Respect the OS-provided configuration base (which may be redirected), then
// pin each application directory. Windows denies renaming the open directory.
// On Linux, look up children through the held fd even if a name is replaced.
struct Directory {
    name: PathBuf,
    handle: File,
}

impl Directory {
    fn open(name: PathBuf) -> Result<Option<Self>> {
        let mut options = File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
                FILE_SHARE_WRITE,
            };
            options
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW);
        }
        let Some(handle) = optional(options.open(&name))? else {
            return Ok(None);
        };
        let meta = handle.metadata()?;
        ensure!(meta.is_dir() && !linked(&meta), "拒绝清理重定向的应用目录");
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // SAFETY: geteuid has no preconditions.
            ensure!(
                meta.uid() == unsafe { libc::geteuid() },
                "本地数据所有者异常"
            );
        }
        Ok(Some(Self { name, handle }))
    }

    fn path(&self) -> PathBuf {
        #[cfg(windows)]
        {
            self.name.clone()
        }
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            PathBuf::from(format!("/proc/self/fd/{}", self.handle.as_raw_fd()))
        }
    }

    fn remove_if_empty(self) -> Result<()> {
        drop(self.handle);
        match fs::remove_dir(self.name) {
            Err(e) if matches!(e.kind(), ErrorKind::DirectoryNotEmpty | ErrorKind::NotFound) => {
                Ok(())
            }
            other => Ok(other?),
        }
    }
}

fn lock(path: &Path) -> Result<File> {
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file() && !linked(&meta), "配置锁文件无效");
    file.try_lock().context("请先退出 RayKoi 并等待代理恢复")?;
    Ok(file)
}

fn package(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("RayKoi-") else {
        return false;
    };
    [
        "-windows-x64.zip",
        "-windows-x64-setup.exe",
        "-linux-x64.AppImage",
        "-linux-x64.deb",
        "-linux-x64.tar.gz",
    ]
    .iter()
    .any(|suffix| {
        rest.strip_suffix(*suffix)
            .filter(|s| s.len() <= 128)
            .and_then(|s| semver::Version::parse(s).ok())
            .is_some_and(|version| {
                let track = version.pre.split('.').next().unwrap_or_default();
                track.is_empty()
                    || track.eq_ignore_ascii_case("alpha")
                    || track.eq_ignore_ascii_case("beta")
            })
    })
}

enum Cache {
    Traffic,
    Updates,
    Offline,
}

#[derive(Default)]
struct Plan {
    files: Vec<PathBuf>,
    directories: Vec<Directory>,
}

impl Plan {
    fn file(&mut self, path: PathBuf) -> Result<()> {
        if let Some(meta) = optional(path.symlink_metadata())? {
            ensure!(meta.is_file() && !linked(&meta), "本地数据文件类型异常");
            self.files.push(path);
        }
        Ok(())
    }

    fn cache(&mut self, name: PathBuf, cache: Cache) -> Result<()> {
        let Some(dir) = Directory::open(name)? else {
            return Ok(());
        };
        for entry in fs::read_dir(dir.path())? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let owned = match cache {
                Cache::Traffic => name.strip_suffix(".json").is_some_and(|s| {
                    s.len() == 64
                        && s.bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                }),
                Cache::Updates
                    if name.strip_prefix("offline-").is_some_and(|id| {
                        id.len() == 6 && id.bytes().all(|b| b.is_ascii_alphanumeric())
                    }) =>
                {
                    self.cache(entry.path(), Cache::Offline)?;
                    continue;
                }
                Cache::Updates => name == "raykoi-updater.exe" || package(&name),
                Cache::Offline => package(&name),
            };
            if owned {
                self.file(entry.path())?;
            }
        }
        // Children come first and all their parent handles stay open.
        self.directories.push(dir);
        Ok(())
    }
}

pub(crate) fn uninstall(keep: bool, remove: impl FnOnce() -> Result<()>) -> Result<()> {
    uninstall_at(super::directory()?, keep, remove)
}

fn uninstall_at(path: PathBuf, keep: bool, remove: impl FnOnce() -> Result<()>) -> Result<()> {
    let expected = if cfg!(windows) { "RayKoi" } else { "raykoi" };
    ensure!(
        path.is_absolute() && path.file_name().is_some_and(|n| n == expected),
        "本地数据目录无效"
    );
    let Some(root) = Directory::open(path)? else {
        return remove();
    };
    let dir = root.path();
    let instance = lock(&dir.join("instance.lock"))?;
    if keep {
        return remove();
    }
    let proxy = lock(&dir.join("proxy.lock"))?;
    for journal in ["system-proxy.json", "system-proxy-kde.json"] {
        ensure!(
            optional(dir.join(journal).symlink_metadata())?.is_none(),
            "系统代理尚未恢复，请重新启动 RayKoi 并正常退出后重试"
        );
    }
    let mut plan = Plan::default();
    for name in LOCAL_FILES {
        plan.file(dir.join(name))?;
    }
    plan.cache(dir.join("traffic.v3"), Cache::Traffic)?;
    plan.cache(dir.join("updates"), Cache::Updates)?;
    // A cancelled privilege prompt or failed package removal must leave the
    // profile intact. Never pass the user's configuration path to pkexec.
    remove()?;
    for file in plan.files {
        fs::remove_file(file)?;
    }
    for folder in plan.directories {
        folder.remove_if_empty()?;
    }
    fs::remove_file(dir.join("proxy.lock"))?;
    drop(proxy);
    fs::remove_file(dir.join("instance.lock"))?;
    drop(instance);
    root.remove_if_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn purge(path: PathBuf) -> Result<()> {
        uninstall_at(path, false, || Ok(()))
    }

    #[test]
    fn keeping_data_or_cancelled_uninstall_preserves_profile() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = profile(&temp)?;
        let mut called = false;
        uninstall_at(root.clone(), true, || {
            called = true;
            Ok(())
        })?;
        assert!(called && root.join("profiles.v1").exists());
        assert!(uninstall_at(root.clone(), false, || anyhow::bail!("cancelled")).is_err());
        assert_eq!(fs::read(root.join("profiles.v1"))?, b"private");
        Ok(())
    }

    fn profile(temp: &tempfile::TempDir) -> Result<PathBuf> {
        let root = temp
            .path()
            .join(if cfg!(windows) { "RayKoi" } else { "raykoi" });
        fs::create_dir(&root)?;
        fs::write(root.join("profiles.v1"), "private")?;
        Ok(root)
    }

    #[test]
    fn removes_owned_data_and_preserves_unrelated_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = profile(&temp)?;
        let traffic = root.join("traffic.v3");
        let updates = root.join("updates");
        let offline = updates.join("offline-A9b1Cd");
        fs::create_dir(&traffic)?;
        fs::create_dir_all(&offline)?;
        for name in LOCAL_FILES {
            fs::write(root.join(name), "private")?;
        }
        let usage = traffic.join(format!("{}.json", "ab".repeat(32)));
        let zip = updates.join("RayKoi-1.2.3-beta.2-windows-x64.zip");
        let helper = updates.join("raykoi-updater.exe");
        for file in [
            &usage,
            &zip,
            &helper,
            &offline.join("RayKoi-1.3.0-linux-x64.deb"),
        ] {
            fs::write(file, "owned")?;
        }
        let retained = [
            root.join("settings.json.bak"),
            traffic.join("other.json"),
            updates.join("RayKoi-personal-windows-x64.zip"),
            updates.join("RayKoi-1.2.3-custom-windows-x64.zip"),
            updates.join("backup.zip"),
        ];
        for file in &retained {
            fs::write(file, "keep")?;
        }
        purge(root.clone())?;
        assert!(LOCAL_FILES.iter().all(|name| !root.join(name).exists()));
        assert!(!usage.exists() && !zip.exists() && !helper.exists() && !offline.exists());
        for file in retained {
            assert_eq!(fs::read_to_string(file)?, "keep");
        }
        Ok(())
    }

    #[test]
    fn busy_instance_proxy_or_pending_recovery_prevents_cleanup() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = profile(&temp)?;
        for name in ["instance.lock", "proxy.lock"] {
            let _guard = super::super::lock(&root.join(name))?;
            assert!(purge(root.clone()).is_err());
            assert!(root.join("profiles.v1").is_file());
        }
        for name in ["system-proxy.json", "system-proxy-kde.json"] {
            let journal = root.join(name);
            fs::write(&journal, "recovery")?;
            assert!(purge(root.clone()).is_err());
            assert_eq!(fs::read_to_string(&journal)?, "recovery");
            assert!(root.join("profiles.v1").is_file());
            fs::remove_file(journal)?;
        }
        purge(root.clone())?;
        assert!(!root.exists());
        purge(root)?;
        Ok(())
    }

    #[test]
    fn redirected_cache_is_rejected_before_deleting_any_data() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = profile(&temp)?;
        let outside = temp.path().join("raykoi-updater.exe");
        fs::write(&outside, "keep")?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(temp.path(), root.join("updates"))?;
        #[cfg(windows)]
        if let Err(error) = std::os::windows::fs::symlink_dir(temp.path(), root.join("updates")) {
            // Creating links requires Developer Mode or an explicit privilege.
            if error.raw_os_error() == Some(1314) {
                return Ok(());
            }
            return Err(error.into());
        }
        assert!(purge(root.clone()).is_err());
        assert!(root.join("profiles.v1").is_file());
        assert_eq!(fs::read_to_string(outside)?, "keep");
        Ok(())
    }
}
