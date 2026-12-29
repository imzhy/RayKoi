use super::{Channel, HELPER, POLL};
use anyhow::{Context, Result, ensure};
use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub(super) struct Process(Option<Child>);

impl Process {
    pub(super) fn id(&self) -> u32 {
        self.0.as_ref().map(Child::id).unwrap_or_default()
    }

    pub(super) fn alive(&mut self) -> Result<bool> {
        Ok(match self.0.as_mut() {
            Some(child) => child.try_wait()?.is_none(),
            None => false,
        })
    }

    pub(super) fn wait(&mut self) {
        let end = Instant::now() + Duration::from_secs(6);
        while self.alive().unwrap_or(false) {
            if Instant::now() >= end {
                // A pending polkit dialog may outlive the deadline. Reap it
                // in the background. With stdin already closed it cannot start.
                if let Some(mut child) = self.0.take() {
                    let _ = thread::Builder::new()
                        .name("tun-reap".into())
                        .spawn(move || child.wait());
                }
                return;
            }
            thread::sleep(POLL);
        }
    }
}

pub(super) fn launch() -> Result<(Process, Channel)> {
    ensure!(Path::new("/dev/net/tun").exists(), "系统缺少 /dev/net/tun");
    let mut child = Command::new("/usr/bin/pkexec")
        .arg("--disable-internal-agent")
        .arg(std::env::current_exe()?)
        .arg(HELPER)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("请确认已安装 /usr/bin/pkexec 并启用桌面授权代理")?;
    let channel = Channel {
        input: Box::new(child.stdout.take().context("无法读取 TUN 状态")?),
        output: Box::new(child.stdin.take().context("无法发送 TUN 配置")?),
    };
    Ok((Process(Some(child)), channel))
}

pub(super) fn connect() -> Result<Channel> {
    // SAFETY: geteuid takes no pointers and only reads the process identity.
    ensure!(unsafe { libc::geteuid() } == 0, "需要管理员授权");
    ensure!(std::env::args_os().len() == 2, "辅助进程参数无效");
    Ok(Channel {
        input: Box::new(io::stdin()),
        output: Box::new(io::stdout()),
    })
}

pub(super) fn staging_dir() -> Result<tempfile::TempDir> {
    Ok(tempfile::Builder::new()
        .prefix("raykoi-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/var/tmp")?)
}

pub(super) fn prepare(name: &str) -> Result<()> {
    ensure!(
        !Path::new("/sys/class/net").join(name).try_exists()?,
        "网卡已存在"
    );
    Ok(())
}

pub(super) fn interrupt(pid: u32) {
    // SAFETY: pid is our own still-unreaped Xray child.
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
}

pub(super) fn totals(name: &str) -> Option<(u64, u64)> {
    let dir = Path::new("/sys/class/net").join(name).join("statistics");
    let read = |key: &str| fs::read_to_string(dir.join(key)).ok()?.trim().parse().ok();
    Some((read("tx_bytes")?, read("rx_bytes")?))
}
