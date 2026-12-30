//! A session owns one core. Neither credentials nor configuration go in argv.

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Core {
    Xray,
    SingBox,
}

impl Core {
    // Only inspect a configuration generated here. The node builder selects
    // the dialect; a subscription can never specify an executable or command.
    pub fn from_config(config: &Value) -> Self {
        if config["outbounds"][0]["type"].is_string() {
            Self::SingBox
        } else {
            Self::Xray
        }
    }

    #[cfg(feature = "desktop")]
    pub fn for_node(node: &crate::node::Node) -> Self {
        if node.uses_sing_box() {
            Self::SingBox
        } else {
            Self::Xray
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Xray => "Xray",
            Self::SingBox => "sing-box",
        }
    }

    pub fn file(self) -> &'static str {
        match self {
            Self::Xray if cfg!(windows) => "xray.exe",
            Self::Xray => "xray",
            Self::SingBox if cfg!(windows) => "sing-box.exe",
            Self::SingBox => "sing-box",
        }
    }

    /// Ordinary launches only. TUN stages a pinned binary instead.
    pub fn resolve(self) -> Result<PathBuf> {
        let key = match self {
            Self::Xray => "XRAY_PATH",
            Self::SingBox => "SING_BOX_PATH",
        };
        let path = match env::var_os(key) {
            Some(path) => PathBuf::from(path),
            None => env::current_exe()
                .context("无法确定客户端所在目录")?
                .with_file_name(self.file()),
        };
        ensure!(
            path.is_file(),
            "找不到 {}，请将 {} 放在客户端同目录，或用 {key} 指定可执行文件",
            self.name(),
            self.file()
        );
        path.canonicalize()
            .with_context(|| format!("无法定位 {} 可执行文件", self.name()))
    }
}

pub struct Engine {
    core: Core,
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
        Self::start_reserved(binary, config, [reserve(ports[0])?, reserve(ports[1])?])
    }

    /// Keep the original sockets open through spawn. Rebinding ephemeral
    /// ports can race another worker's fork before its exec closes the sockets.
    pub(crate) fn start_reserved(
        binary: &Path,
        config: &Value,
        reservations: [TcpListener; 2],
    ) -> Result<Self> {
        let ports = [reservations[0].local_addr()?, reservations[1].local_addr()?];
        let core = Core::from_config(config);
        let data = serde_json::to_vec(config).context("生成内核配置失败")?;

        let binary = binary.canonicalize().context("无法定位内核可执行文件")?;
        let assets = binary.parent().context("无法确定内核目录")?;
        let is_tun = config["inbounds"].as_array().is_some_and(|items| {
            items
                .iter()
                .any(|i| i["protocol"] == "tun" || i["type"] == "tun")
        });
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
        match core {
            Core::Xray => {
                command
                    .args(["run", "-format", "json", "-c", "stdin:"])
                    .env_remove("xray.location.asset")
                    .env("XRAY_LOCATION_ASSET", assets)
                    // Xray otherwise merges files from this directory even with -c.
                    .env_remove("xray.location.confdir")
                    .env_remove("XRAY_LOCATION_CONFDIR");
            }
            Core::SingBox => {
                // Resolve only the local rule sets shipped alongside this core.
                command.current_dir(assets).args(["run", "-c", "stdin"]);
            }
        }
        command
            .stdin(Stdio::piped())
            // Core logs can contain credentials or the original configuration.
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
        // On Linux a concurrent child would briefly inherit the listeners
        // until exec. Only serialize fork and handoff, never core readiness.
        #[cfg(target_os = "linux")]
        static SPAWN: std::sync::Mutex<()> = std::sync::Mutex::new(());
        #[cfg(target_os = "linux")]
        let spawning = SPAWN.lock().unwrap_or_else(|err| err.into_inner());
        let mut child = command
            .spawn()
            .with_context(|| format!("无法启动 {}，请检查文件权限和系统架构", core.name()))?;
        let guard = match crate::lifetime::guard(&child) {
            Ok(guard) => guard,
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err);
            }
        };
        let mut engine = Self {
            core,
            child,
            _guard: guard,
        };
        let mut stdin = engine.child.stdin.take().context("无法打开内核输入管道")?;
        drop(reservations);
        #[cfg(target_os = "linux")]
        drop(spawning);
        // A stalled executable must not block the startup deadline in write_all.
        // Both cores read their configuration through EOF.
        let writer = thread::Builder::new()
            .name("core-config".into())
            .spawn(move || stdin.write_all(&data))
            .context("无法创建内核配置写入线程")?;
        // The local sing-box rules contain over 100k domains. Allow time to
        // index them on slower machines, within the helper's 30s handshake.
        let timeout = if core == Core::SingBox && config["route"]["rule_set"].is_array() {
            Duration::from_secs(20)
        } else {
            START_TIMEOUT
        };
        let deadline = Instant::now() + timeout;
        while !writer.is_finished() {
            engine.check_startup(deadline)?;
            thread::sleep(CHECK_INTERVAL);
        }
        writer
            .join()
            .map_err(|_| anyhow::anyhow!("内核配置写入线程异常"))?
            .context("无法向内核发送配置")?;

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
        ensure!(
            Instant::now() < deadline,
            "{} 启动超时，本地代理未就绪",
            self.core.name()
        );
        Ok(())
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn poll(&mut self) -> Result<()> {
        if let Some(status) = self.child.try_wait().context("无法查询内核状态")? {
            if self.core == Core::Xray && status.code() == Some(23) {
                bail!("Xray 拒绝了配置，请检查节点参数和内核版本");
            }
            bail!("{} 意外退出（{status}）", self.core.name());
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
