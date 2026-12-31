//! A small second process owns the system settings. If the GUI is terminated,
//! its private pipe closes and this process restores the original settings.
use crate::{Ports, store, system_proxy};
use anyhow::{Context, Result, ensure};
use std::{
    io::{self, BufRead, Read, Write},
    process::{Child, Command, Stdio},
};

pub fn recover() -> Result<()> {
    let dir = store::directory()?;
    let _lock = store::lock(&dir.join("proxy.lock"))?;
    system_proxy::recover(&dir)
}

pub fn run() -> Result<()> {
    let mut input = io::stdin().lock();
    let mut request = String::new();
    (&mut input).take(32).read_line(&mut request)?;
    let (http, socks) = request.trim().split_once(' ').context("无效的代理参数")?;
    let dir = store::directory()?;
    let _lock = store::lock(&dir.join("proxy.lock"))?;
    let mut guard = system_proxy::Guard::enable(&dir, http.parse()?, socks.parse()?)?;
    writeln!(io::stdout(), "READY")?;
    io::stdout().flush()?;
    let _ = input.read(&mut [0]);
    guard.restore()
}

pub struct Watcher(Child);

impl Watcher {
    pub fn start(ports: Ports) -> Result<Self> {
        let mut cmd = Command::new(std::env::current_exe()?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut helper = Self(
            cmd.arg("--proxy-watch")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?,
        );
        writeln!(
            helper.0.stdin.as_mut().unwrap(),
            "{} {}",
            ports.http,
            ports.socks
        )?;
        let mut result = String::new();
        io::BufReader::new(helper.0.stdout.take().unwrap()).read_line(&mut result)?;
        ensure!(
            result.trim() == "READY",
            "系统代理切换失败，请检查桌面设置和权限，或在应用中手动配置本地代理"
        );
        Ok(helper)
    }

    pub fn check(&mut self) -> Result<()> {
        ensure!(self.0.try_wait()?.is_none(), "系统代理管理进程意外退出");
        Ok(())
    }

    pub fn restore(&mut self) -> Result<()> {
        drop(self.0.stdin.take());
        if !self.0.wait()?.success() {
            recover().context("系统代理恢复失败，已保留记录，下次打开时重试")?;
        }
        Ok(())
    }
}
impl Drop for Watcher {
    fn drop(&mut self) {
        if self.0.stdin.is_some() {
            let _ = self.restore();
        }
    }
}
