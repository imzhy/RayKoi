//! Select Vulkan before creating the desktop. Never change a login session's
//! library paths, replace a GPU driver, or initialize graphics for CLI helpers.
use anyhow::{Context, Result, ensure};
use std::{
    env,
    ffi::CString,
    os::unix::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
};

const DRIVER: &str = "runtime/lavapipe/lvp_icd.x86_64.json";
const LOADER: &str = "runtime/vulkan/libvulkan.so.1";

fn preload(path: &Path) -> bool {
    let Ok(name) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: name is NUL terminated. Keep the handle for the lifetime of
    // wgpu. Its subsequent dlopen("libvulkan.so.1") reuses this SONAME.
    unsafe { !libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL).is_null() }
}

fn software_command(exe: &Path, manifest: &Path) -> Command {
    let mut command = Command::new(exe);
    command
        .args(env::args_os().skip(1))
        .env("RAYKOI_RENDERER", "software")
        .env("VK_ICD_FILENAMES", manifest)
        .env("VK_DRIVER_FILES", manifest)
        .env_remove("VK_ADD_DRIVER_FILES")
        .env_remove("VK_LOADER_DRIVERS_SELECT")
        .env_remove("VK_LOADER_DRIVERS_DISABLE")
        .env_remove("VK_INSTANCE_LAYERS");
    command
}

fn runtime(exe: &Path) -> Result<(PathBuf, PathBuf)> {
    let dir = exe.parent().context("无法定位 RayKoi 运行库")?;
    Ok((dir.join(DRIVER), dir.join(LOADER)))
}

pub fn prepare() -> Result<()> {
    let exe = env::current_exe()?;
    let (manifest, loader) = runtime(&exe)?;
    if env::var("RAYKOI_RENDERER").as_deref() == Ok("software") {
        ensure!(manifest.is_file(), "缺少内置软件渲染器，需重新安装 RayKoi");
        if env::var_os("VK_ICD_FILENAMES").as_deref() != Some(manifest.as_os_str())
            || env::var_os("VK_DRIVER_FILES").as_deref() != Some(manifest.as_os_str())
        {
            // Explicit software requests enter with the same isolated ICD
            // selection as automatic retries, before starting any workers.
            return Err(software_command(&exe, &manifest).exec().into());
        }
        ensure!(preload(&loader), "无法加载 RayKoi 内置 Vulkan 运行库");
        // Keep Mesa's ELF headers intact. Preload dependencies in verified
        // order, only in software mode, with no global search path changes.
        let dir = manifest.parent().context("无法定位软件渲染器")?;
        for name in include_str!("../scripts/lavapipe-libraries.txt").lines() {
            ensure!(preload(&dir.join(name)), "无法加载内置图形库 {name}");
        }
    } else if !preload(Path::new("libvulkan.so.1")) && loader.is_file() {
        // Even without a system loader, a vendor ICD may still be usable.
        preload(&loader);
    }
    Ok(())
}

/// Only called for the first renderer creation failure. A fresh loader must
/// rediscover ICDs, so replace this process (same PID and arguments) once.
pub fn retry() -> Result<()> {
    if env::var("RAYKOI_RENDERER").as_deref() == Ok("software") {
        return Ok(());
    }
    let exe = env::current_exe()?;
    let (manifest, _) = runtime(&exe)?;
    if manifest.is_file() {
        eprintln!("RAYKOI_RENDERER_FALLBACK=renderer");
        return Err(software_command(&exe, &manifest).exec()).context("无法切换至软件渲染");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_driver_is_relative_to_binary_and_confined_to_child() {
        let exe = Path::new("/test dir/raykoi");
        let (manifest, loader) = runtime(exe).unwrap();
        assert_eq!(loader, Path::new("/test dir/runtime/vulkan/libvulkan.so.1"));
        let command = software_command(exe, &manifest);
        let env: std::collections::HashMap<_, _> = command.get_envs().collect();
        for key in ["VK_ICD_FILENAMES", "VK_DRIVER_FILES"] {
            assert_eq!(env[std::ffi::OsStr::new(key)], Some(manifest.as_os_str()));
        }
        assert_eq!(env[std::ffi::OsStr::new("VK_ADD_DRIVER_FILES")], None);
        assert!(!env.contains_key(std::ffi::OsStr::new("LD_LIBRARY_PATH")));
    }
}
