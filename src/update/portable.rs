//! Install a verified portable archive after the old process has exited.
//! Touch individual package files only, leaving user files in place.
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

const BINARIES: [&str; 3] = if cfg!(windows) {
    ["raykoi.exe", "xray.exe", "sing-box.exe"]
} else {
    ["raykoi", "xray", "sing-box"]
};

// Keep in sync with scripts/package.py and scripts/bundle_linux.py.
fn package_file(folder: &str, name: &str) -> bool {
    match folder {
        "" => {
            BINARIES.contains(&name)
                || matches!(
                    name,
                    "LICENSE"
                        | "LICENSE-Xray.txt"
                        | "LICENSE-sing-box.txt"
                        | "README.md"
                        | "THIRD-PARTY-NOTICES.txt"
                        | "geoip.dat"
                        | "geosite.dat"
                        | "geoip-cn.json"
                        | "geosite-cn.json"
                )
                || (cfg!(windows) && matches!(name, "wintun.dll" | "LICENSE-Wintun.txt"))
        }
        "docs/" => name.ends_with(".md"),
        "runtime/" => name == "manifest.json",
        "runtime/vulkan/" => name == "libvulkan.so.1",
        "runtime/lavapipe/" => {
            matches!(name, "libvulkan_lvp.so" | "lvp_icd.x86_64.json")
                || include_str!("../../scripts/lavapipe-libraries.txt")
                    .lines()
                    .any(|lib| name == lib)
        }
        "runtime/licenses/" => name.ends_with(".txt"),
        _ => false,
    }
}

enum Undo {
    Rename(PathBuf, PathBuf),
    RemoveEmptyDir(PathBuf),
}

fn apply(
    staged: &Path,
    target: &Path,
    backup: &Path,
    folder: &str,
    undo: &mut Vec<Undo>,
) -> Result<()> {
    let mut entries = fs::read_dir(staged.join(folder))?.collect::<std::io::Result<Vec<_>>>()?;
    // Swap the launchable executable last.
    entries.sort_by_key(|entry| (entry.file_name() == BINARIES[0], entry.file_name()));
    for entry in entries {
        let name = entry
            .file_name()
            .into_string()
            .ok()
            .context("安装包文件名无效")?;
        let relative = format!("{folder}{name}");
        let live = target.join(&relative);
        let saved = backup.join(&relative);
        let kind = entry.file_type()?;
        if kind.is_dir() {
            ensure!(
                relative == "docs"
                    || (cfg!(target_os = "linux")
                        && matches!(
                            relative.as_str(),
                            "runtime" | "runtime/lavapipe" | "runtime/vulkan" | "runtime/licenses"
                        )),
                "安装包目录无效"
            );
            match fs::create_dir(&live) {
                Ok(()) => undo.push(Undo::RemoveEmptyDir(live)),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    ensure!(live.symlink_metadata()?.is_dir(), "更新目录不是普通目录");
                }
                Err(e) => return Err(e.into()),
            }
            fs::create_dir(saved)?;
            apply(staged, target, backup, &format!("{relative}/"), undo)?;
            continue;
        }
        ensure!(
            kind.is_file() && package_file(folder, &name),
            "安装包包含无效文件"
        );
        match live.symlink_metadata() {
            Ok(meta) => {
                ensure!(meta.is_file(), "无法替换非普通文件");
                fs::rename(&live, &saved)?;
                undo.push(Undo::Rename(saved, live.clone()));
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        fs::rename(entry.path(), &live)?;
        undo.push(Undo::Rename(live, entry.path()));
    }
    Ok(())
}

pub(super) fn validate(staged: &Path, target: &Path) -> Result<()> {
    for root in [staged, target] {
        ensure!(root.symlink_metadata()?.is_dir(), "便携版目录无效");
        for binary in BINARIES {
            let metadata = root.join(binary).symlink_metadata()?;
            ensure!(metadata.is_file() && metadata.len() > 0, "便携版程序不完整");
            #[cfg(unix)]
            if root == staged {
                use std::os::unix::fs::PermissionsExt;
                ensure!(
                    metadata.permissions().mode() & 0o100 != 0,
                    "更新程序缺少执行权限"
                );
            }
        }
    }
    ensure!(
        !target.canonicalize()?.starts_with(staged.canonicalize()?),
        "更新目录冲突"
    );
    Ok(())
}

pub(super) fn replace(
    staged: &Path,
    target: &Path,
    restart: impl FnOnce() -> Result<()>,
) -> Result<()> {
    validate(staged, target)?;
    let backup = tempfile::Builder::new()
        .prefix(".raykoi-backup-")
        .tempdir_in(target)?;
    let mut undo = Vec::new();
    // A complete archive may still contain an executable the OS cannot launch.
    // Keep the old files until the replacement process has actually spawned.
    let result = apply(staged, target, backup.path(), "", &mut undo).and_then(|()| restart());
    if let Err(error) = result {
        let mut restored = true;
        for operation in undo.into_iter().rev() {
            let result = match operation {
                Undo::Rename(from, to) => fs::rename(from, to),
                Undo::RemoveEmptyDir(dir) => fs::remove_dir(dir),
            };
            restored &= result.is_ok();
        }
        if !restored {
            return Err(error)
                .with_context(|| format!("未能完整回滚，备份保留在 {}", backup.keep().display()));
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(root: &Path, contents: &str) -> Result<()> {
        fs::create_dir(root.join("docs"))?;
        for binary in BINARIES {
            fs::write(root.join(binary), contents)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(root.join(binary), fs::Permissions::from_mode(0o755))?;
            }
        }
        fs::write(root.join("docs/usage.md"), contents)?;
        Ok(())
    }

    #[test]
    fn upgrades_in_place_without_replacing_user_files() -> Result<()> {
        let old = tempfile::tempdir()?;
        let new = tempfile::tempdir()?;
        package(old.path(), "old")?;
        package(new.path(), "new")?;
        fs::write(old.path().join("docs/notes.md"), "keep")?;
        fs::write(old.path().join("config.json"), "keep")?;
        fs::write(new.path().join("geosite.dat"), "data")?;
        replace(new.path(), old.path(), || Ok(()))?;
        for file in BINARIES.into_iter().chain(["docs/usage.md"]) {
            assert_eq!(fs::read_to_string(old.path().join(file))?, "new");
        }
        for file in ["config.json", "docs/notes.md"] {
            assert_eq!(fs::read_to_string(old.path().join(file))?, "keep");
        }
        assert_eq!(fs::read_to_string(old.path().join("geosite.dat"))?, "data");
        Ok(())
    }

    #[test]
    fn failed_restart_restores_the_old_program_and_removes_new_files() -> Result<()> {
        let old = tempfile::tempdir()?;
        let new = tempfile::tempdir()?;
        package(old.path(), "old")?;
        package(new.path(), "new")?;
        fs::write(new.path().join("geosite.dat"), "data")?;
        let result = replace(new.path(), old.path(), || {
            assert_eq!(fs::read_to_string(old.path().join(BINARIES[0]))?, "new");
            assert!(old.path().join("geosite.dat").is_file());
            Err(std::io::Error::from(ErrorKind::PermissionDenied).into())
        });
        assert_eq!(
            result
                .unwrap_err()
                .downcast::<std::io::Error>()
                .unwrap()
                .kind(),
            ErrorKind::PermissionDenied
        );
        for file in BINARIES.into_iter().chain(["docs/usage.md"]) {
            assert_eq!(fs::read_to_string(old.path().join(file))?, "old");
            assert_eq!(fs::read_to_string(new.path().join(file))?, "new");
        }
        assert!(!old.path().join("geosite.dat").exists());
        Ok(())
    }

    #[test]
    fn rolls_back_on_conflict_and_refuses_unrelated_directories() -> Result<()> {
        let old = tempfile::tempdir()?;
        let new = tempfile::tempdir()?;
        package(new.path(), "new")?;
        assert!(replace(new.path(), old.path(), || panic!("unexpected restart")).is_err());
        package(old.path(), "old")?;
        fs::write(old.path().join("LICENSE"), "old")?;
        fs::write(new.path().join("LICENSE"), "new")?;
        fs::write(new.path().join("README.md"), "new")?;
        // This conflict sorts after the new README and the replaced license and guide.
        fs::create_dir(old.path().join("geoip.dat"))?;
        fs::write(new.path().join("geoip.dat"), "data")?;
        assert!(replace(new.path(), old.path(), || panic!("unexpected restart")).is_err());
        for file in BINARIES.into_iter().chain(["LICENSE", "docs/usage.md"]) {
            assert_eq!(fs::read_to_string(old.path().join(file))?, "old");
            assert_eq!(fs::read_to_string(new.path().join(file))?, "new");
        }
        assert!(!old.path().join("README.md").exists());
        assert!(old.path().join("geoip.dat").is_dir());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinks_in_either_tree() -> Result<()> {
        for in_source in [false, true] {
            let old = tempfile::tempdir()?;
            let new = tempfile::tempdir()?;
            package(old.path(), "old")?;
            package(new.path(), "new")?;
            let (linked, other) = if in_source {
                (&new, &old)
            } else {
                (&old, &new)
            };
            std::os::unix::fs::symlink("docs", linked.path().join("geoip.dat"))?;
            fs::write(other.path().join("geoip.dat"), "data")?;
            assert!(replace(new.path(), old.path(), || panic!("unexpected restart")).is_err());
            assert!(linked.path().join("geoip.dat").is_symlink());
        }
        Ok(())
    }
}
