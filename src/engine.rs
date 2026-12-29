//! Own exactly one Xray process. The configuration only travels over its stdin.

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    env,
    io::Write,
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const START_TIMEOUT: Duration = Duration::from_secs(8);
const CHECK_INTERVAL: Duration = Duration::from_millis(50);

/// Use the explicitly selected file or the bundled executable. Do not search PATH.
pub fn resolve() -> Result<PathBuf> {
    let path = match env::var_os("XRAY_PATH") {
        Some(path) => PathBuf::from(path),
        None => env::current_exe()
            .context("无法确定客户端所在目录")?
            .with_file_name(if cfg!(windows) { "xray.exe" } else { "xray" }),
    };
    ensure!(
        path.is_file(),
        "找不到 Xray，请将内核放在客户端同目录，或用 XRAY_PATH 指定可执行文件"
    );
    path.canonicalize().context("无法定位 Xray 可执行文件")
}

pub struct Engine {
    child: Child,
    _guard: crate::lifetime::Guard,
}

impl Engine {
    /// Wait for local listeners only. A successful launch cannot prove that the
    /// configured remote server is reachable or accepts the supplied credentials.
    pub fn start(binary: &Path, config: &Value, socks_port: u16, http_port: u16) -> Result<Self> {
        ensure!(socks_port != 0 && http_port != 0, "代理端口不能为 0");
        ensure!(socks_port != http_port, "SOCKS5 与 HTTP 需要使用不同的端口");
        let ports = [socks_port, http_port].map(|p| SocketAddr::from((Ipv4Addr::LOCALHOST, p)));
        // Keep both ports reserved until just before sending the config. This
        // also prevents an existing proxy from passing our readiness check.
        let reserve = |addr: SocketAddr| {
            TcpListener::bind(addr).with_context(|| format!("无法监听 {addr}，端口可能已被占用"))
        };
        let reservations = [reserve(ports[0])?, reserve(ports[1])?];
        let data = serde_json::to_vec(config).context("生成 Xray 配置失败")?;

        let binary = binary.canonicalize().context("无法定位 Xray 可执行文件")?;
        let assets = binary.parent().context("无法确定内核目录")?;
        let is_tun = config["inbounds"]
            .as_array()
            .is_some_and(|items| items.iter().any(|i| i["protocol"] == "tun"));
        let mut command = Command::new(&binary);
        if is_tun {
            command.env_clear().current_dir(assets);
            #[cfg(windows)]
            {
                use std::os::windows::ffi::OsStringExt;
                let mut buf = [0u16; 32768];
                let n = unsafe {
                    windows_sys::Win32::System::SystemInformation::GetWindowsDirectoryW(
                        buf.as_mut_ptr(),
                        buf.len() as u32,
                    )
                } as usize;
                ensure!(n > 0 && n < buf.len(), "无法确定系统目录");
                command.env("SystemRoot", std::ffi::OsString::from_wide(&buf[..n]));
            }
        }
        command
            .env_remove("xray.location.asset")
            .env("XRAY_LOCATION_ASSET", assets);
        command
            .args(["run", "-format", "json", "-c", "stdin:"])
            // Xray otherwise merges files from this directory even with -c.
            .env_remove("xray.location.confdir")
            .env_remove("XRAY_LOCATION_CONFDIR")
            .stdin(Stdio::piped())
            // Xray errors can include the original configuration or a UUID.
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(if is_tun {
                0x0000_0200
            } else {
                CREATE_NO_WINDOW
            });
        }

        crate::lifetime::prepare(&mut command);
        let mut child = command
            .spawn()
            .context("无法启动 Xray，请检查文件权限和系统架构")?;
        let guard = match crate::lifetime::guard(&child) {
            Ok(guard) => guard,
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err);
            }
        };
        let mut engine = Self {
            child,
            _guard: guard,
        };
        let mut stdin = engine
            .child
            .stdin
            .take()
            .context("无法打开 Xray 输入管道")?;
        drop(reservations);
        // A stalled executable must not block the startup deadline in write_all.
        // Dropping stdin after the write sends the EOF Xray expects.
        let writer = thread::Builder::new()
            .name("xray-config".into())
            .spawn(move || stdin.write_all(&data))
            .context("无法创建 Xray 配置写入线程")?;
        let deadline = Instant::now() + START_TIMEOUT;
        while !writer.is_finished() {
            engine.check_startup(deadline)?;
            thread::sleep(CHECK_INTERVAL);
        }
        writer
            .join()
            .map_err(|_| anyhow::anyhow!("Xray 配置写入线程异常"))?
            .context("无法向 Xray 发送配置")?;

        loop {
            engine.check_startup(deadline)?;
            if ports
                .iter()
                .all(|addr| TcpStream::connect_timeout(addr, CHECK_INTERVAL).is_ok())
            {
                engine.poll()?;
                return Ok(engine);
            }
            thread::sleep(CHECK_INTERVAL);
        }
    }

    fn check_startup(&mut self, deadline: Instant) -> Result<()> {
        self.poll()?;
        ensure!(Instant::now() < deadline, "Xray 启动超时，本地代理未就绪");
        Ok(())
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn poll(&mut self) -> Result<()> {
        if let Some(status) = self.child.try_wait().context("无法查询 Xray 状态")? {
            if status.code() == Some(23) {
                bail!("Xray 拒绝了配置，请检查节点参数和内核版本");
            }
            bail!("Xray 意外退出（{status}）");
        }
        Ok(())
    }

    pub fn stop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch_error(socks: u16, http: u16) -> String {
        Engine::start(Path::new("missing-xray"), &Value::Null, socks, http)
            .err()
            .expect("startup must be rejected before spawning")
            .to_string()
    }

    #[test]
    fn rejects_invalid_ports() {
        assert!(launch_error(0, 1080).contains("不能为 0"));
        assert!(launch_error(1080, 1080).contains("不同"));
    }

    #[test]
    fn identifies_an_occupied_listener_before_spawn() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(launch_error(port, if port == 1 { 2 } else { 1 }).contains(&port.to_string()));
    }
}
