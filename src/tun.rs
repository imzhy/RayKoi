//! One user-authorized, short-lived helper owns the TUN adapter and selected core.
//! No system proxy, DNS or persistent routes are changed by the GUI.
//! The helper accepts a bounded typed request, never an executable, a path,
//! a command line, or a raw core configuration.

#[cfg(target_os = "linux")]
#[path = "tun/linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "tun/windows.rs"]
mod platform;

use crate::{
    Ports,
    engine::{Core, Engine},
    routing::Rules,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    net::Ipv4Addr,
    path::Path,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const HELPER: &str = "--tun-helper";
const MAX_REQUEST: usize = 1024 * 1024;
const READY: u8 = 1;
const POLL: Duration = Duration::from_millis(100);

struct Channel {
    input: Box<dyn Read + Send>,
    output: Box<dyn Write + Send>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    link: String,
    socks: u16,
    http: u16,
    rules: Rules,
}

// Split the IPv4 tree at excluded prefixes. Routes are attached only to the
// temporary adapter. Do not replace the system default route or capture LAN,
// loopback, DHCP, carrier-grade NAT, multicast or other link-local traffic.
fn routes() -> Vec<String> {
    const SKIP: [(u32, u8); 8] = [
        (0x00000000, 8),
        (0x0a000000, 8),
        (0x64400000, 10),
        (0x7f000000, 8),
        (0xa9fe0000, 16),
        (0xac100000, 12),
        (0xc0a80000, 16),
        (0xe0000000, 3),
    ];
    fn visit(base: u32, prefix: u8, out: &mut Vec<String>) {
        let end = base | u32::MAX.checked_shr(prefix.into()).unwrap_or(0);
        for (network, bits) in SKIP {
            if network >= base && network <= end {
                if bits > prefix {
                    visit(base, prefix + 1, out);
                    visit(base | (1 << (31 - prefix)), prefix + 1, out);
                }
                return;
            }
        }
        out.push(format!("{}/{prefix}", Ipv4Addr::from(base)));
    }
    // IPv6 global unicast, leaving ULA and link-local routes intact.
    let mut result = vec!["2000::/3".to_owned()];
    visit(0, 0, &mut result);
    result
}

fn adapter(pid: u32) -> String {
    format!("raykoi{pid}")
}

impl Request {
    fn config(&self, name: &str) -> Result<Value> {
        ensure!(
            self.socks >= 1024 && self.http >= 1024 && self.socks != self.http,
            "TUN 需要两个不同的非特权端口（1024–65535）"
        );
        let ports = Ports {
            socks: self.socks,
            http: self.http,
        };
        let mut config = self.rules.config(ports, &self.link)?;
        if Core::from_config(&config) == Core::SingBox {
            crate::routing::append_sing_box_tun(&mut config, name, routes())?;
            return Ok(config);
        }
        config["inbounds"]
            .as_array_mut()
            .context("缺少入站配置")?
            .push(json!({
                "tag": "tun", "protocol": "tun", "port": 0,
                "settings": {
                    "name": name,
                    "mtu": 1400,
                    "gateway": ["198.18.0.1/30", "fd73:6c69:6e6b::1/126"],
                    "autoSystemRoutingTable": routes(),
                    // Bind all Xray egress sockets to the real network interface,
                    // including direct outbounds, instead of pinning a stale node IP.
                    "autoOutboundsInterface": "auto"
                },
                "sniffing": {
                    "enabled": true, "destOverride": ["http", "tls", "quic"], "routeOnly": true
                }
            }));
        Ok(config)
    }
}

pub struct Session {
    process: platform::Process,
    control: Option<Box<dyn Write + Send>>,
    pid: u32,
}

impl Session {
    pub fn start(link: &str, ports: Ports, rules: &Rules) -> Result<Self> {
        let request = Request {
            link: link.to_owned(),
            socks: ports.socks,
            http: ports.http,
            rules: rules.clone(),
        };
        // Validate before prompting. The helper always repeats validation.
        request.config("raykoi0")?;
        let data = serde_json::to_vec(&request)?;
        ensure!(data.len() <= MAX_REQUEST, "TUN 配置过大");
        let (process, mut channel) = platform::launch()?;
        let mut session = Self {
            process,
            control: Some(channel.output),
            pid: 0,
        };

        // Do not send the request before authorization. In particular, late
        // approval after the timeout must not start a tunnel without its GUI.
        let (tx, rx) = mpsc::channel();
        // Synchronous Windows pipe handles serialize reads and writes even
        // across duplicates. Do not wait for the PID until the request is sent.
        let (sent, resume) = mpsc::channel();
        thread::Builder::new()
            .name("tun-ready".into())
            .spawn(move || {
                let mut ready = [0];
                if channel.input.read_exact(&mut ready).is_ok()
                    && ready == [READY]
                    && tx.send(0).is_ok()
                    && resume.recv().is_ok()
                {
                    let mut pid = [0; 4];
                    if channel.input.read_exact(&mut pid).is_ok() {
                        let _ = tx.send(u32::from_le_bytes(pid));
                    }
                }
            })?;
        rx.recv_timeout(Duration::from_secs(90))
            .context("TUN 未授权或辅助进程未就绪")?;
        let writer = session.control.as_mut().unwrap();
        writer.write_all(&(data.len() as u32).to_le_bytes())?;
        writer.write_all(&data)?;
        writer.flush()?;
        sent.send(()).context("TUN 握手中断")?;
        session.pid = rx
            .recv_timeout(Duration::from_secs(30))
            .context("TUN 启动失败，请检查发行包内核、驱动、路由冲突和端口")?;
        ensure!(
            session.pid > 0,
            "TUN 运行文件缺失或校验失败，请使用完整的官方发行包"
        );
        session.poll()?;
        Ok(session)
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn totals(&self) -> Option<(u64, u64)> {
        platform::totals(&adapter(self.process.id()))
    }

    pub fn poll(&mut self) -> Result<()> {
        ensure!(
            self.control.is_some() && self.process.alive()?,
            "TUN 辅助进程已退出"
        );
        Ok(())
    }

    pub fn stop(&mut self) {
        // The same EOF occurs if the GUI crashes. Wait for the core to release
        // sockets and routes before letting another connection start.
        if self.control.take().is_some() {
            self.process.wait();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Called before initializing the GUI, tray, store or CLI argument parser.
pub fn dispatch() -> bool {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new(HELPER)) {
        return false;
    }
    // Never print or send deserialization errors: they could include credentials.
    if platform::connect().and_then(serve).is_err() {
        std::process::exit(1);
    }
    true
}

fn read_request(mut input: impl Read) -> Result<Request> {
    let mut bytes = [0; 4];
    input.read_exact(&mut bytes)?;
    let len = u32::from_le_bytes(bytes) as usize;
    ensure!(len <= MAX_REQUEST, "请求过大");
    let mut data = vec![0; len];
    input.read_exact(&mut data)?;
    Ok(serde_json::from_slice(&data)?)
}

fn serve(mut channel: Channel) -> Result<()> {
    channel.output.write_all(&[READY])?;
    channel.output.flush()?;
    let request = read_request(&mut channel.input)?;
    let name = adapter(std::process::id());
    let config = request.config(&name)?;
    let core = Core::from_config(&config);
    let temp = platform::staging_dir()?;
    if let Err(error) = stage(temp.path(), core, request.rules.needs_geo()) {
        channel.output.write_all(&0u32.to_le_bytes())?;
        channel.output.flush()?;
        return Err(error);
    }
    platform::prepare(&name)?;
    let mut engine = Engine::start(
        &temp.path().join(core.file()),
        &config,
        request.socks,
        request.http,
    )?;
    let result = (|| -> Result<()> {
        // The local listeners alone do not prove the adapter exists.
        let end = Instant::now() + Duration::from_secs(5);
        while platform::totals(&name).is_none() {
            engine.poll()?;
            ensure!(Instant::now() < end, "TUN 网卡未就绪");
            thread::sleep(POLL);
        }
        channel.output.write_all(&engine.pid().to_le_bytes())?;
        channel.output.flush()?;
        // Treat any further input, EOF or pipe error as a stop. The read
        // must not prevent noticing a failed core.
        let (closed, stop) = mpsc::channel();
        thread::Builder::new()
            .name("tun-control".into())
            .spawn(move || {
                let _ = channel.input.read(&mut [0]);
                let _ = closed.send(());
            })?;
        while stop.recv_timeout(POLL) == Err(mpsc::RecvTimeoutError::Timeout) {
            engine.poll()?;
        }
        Ok(())
    })();
    // Allow normal route/interface cleanup before enforcing a hard stop.
    if engine.poll().is_ok() {
        platform::interrupt(engine.pid());
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end && engine.poll().is_ok() {
            thread::sleep(POLL);
        }
    }
    engine.stop();
    result
}

// Never elevate a user-selected executable or run in the package directory.
// Copy only pinned content into a fresh protected directory. Hash the actual
// bytes written, avoiding any check-then-reopen race against package changes.
fn stage(dir: &Path, core: Core, geo: bool) -> Result<()> {
    let exe = std::env::current_exe()?;
    let copy = |name: &str, hash: &str| -> Result<()> {
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_OPEN_REPARSE_POINT, SECURITY_IDENTIFICATION,
            };
            options
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .security_qos_flags(SECURITY_IDENTIFICATION);
        }
        let input = options.open(exe.with_file_name(name))?;
        let metadata = input.metadata()?;
        ensure!(
            metadata.is_file() && metadata.len() < 128 * 1024 * 1024,
            "无效运行文件"
        );
        let mut data = Vec::new();
        input.take(128 * 1024 * 1024).read_to_end(&mut data)?;
        ensure!(valid(&data, hash), "运行文件校验失败");
        let mut file = fs::File::create_new(dir.join(name))?;
        file.write_all(&data)?;
        Ok(())
    };
    #[cfg(target_os = "linux")]
    let hash = match core {
        Core::Xray => "1c5640ac2686869b34620ced0677c46482279bd371fb290dc4bade4a5fec7fcd",
        Core::SingBox => "e65b2468a3da341e2e12f0497014d3ce8456d512483f512f4e629721e61ebe0c",
    };
    #[cfg(windows)]
    let hash = match core {
        Core::Xray => "ae822a90c80378365c4656b6606b3f226d36aa7cd4c1255c37fb8f031fcab3eb",
        Core::SingBox => "a6537f3611a5b3859569d4669cc25668d6989d90b2345782e8b94754a7fd168c",
    };
    copy(core.file(), hash)?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.join(core.file()), fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(windows)]
    copy(
        "wintun.dll",
        "e5da8447dc2c320edc0fc52fa01885c103de8c118481f683643cacc3220dafce",
    )?;
    if geo {
        let hashes = match core {
            Core::Xray => [
                "ee2eef2e340ee28729eb2a81929e20fc4662a98151f893f1a04bf4b275606ffc",
                "e67c75a7b9679e34f46bc0818d2549c573a9ce5a3190982f61590b2957f559ad",
            ],
            Core::SingBox => [
                "e434d61ada5631e759af206fb0c779257b14fe11ec89060bb409feb737905942",
                "18c5125abc483f6515e614ae3ad0b466f84b2625883dde60e76dbab04574d897",
            ],
        };
        for (file, hash) in core.geo_files().into_iter().zip(hashes) {
            copy(file, hash)?;
        }
    }
    Ok(())
}

fn valid(bytes: &[u8], expected: &str) -> bool {
    let mut hash = String::new();
    for byte in Sha256::digest(bytes) {
        use std::fmt::Write;
        let _ = write!(hash, "{byte:02x}");
    }
    hash == expected
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::IpAddr;

    fn request() -> Request {
        Request {
            link:
                "vless://00112233-4455-4677-8899-aabbccddeeff@example.com:443?type=ws&security=tls"
                    .into(),
            socks: 1080,
            http: 8080,
            rules: Rules::default(),
        }
    }

    #[test]
    fn only_public_unicast_uses_adapter() {
        let nets: Vec<ipnet::IpNet> = routes().iter().map(|s| s.parse().unwrap()).collect();
        let matches = |ip: &str| {
            let addr: IpAddr = ip.parse().unwrap();
            nets.iter().filter(|net| net.contains(&addr)).count()
        };
        for ip in [
            "0.0.0.0",
            "10.0.0.0",
            "10.255.255.255",
            "127.0.0.1",
            "169.254.0.4",
            "100.127.255.255",
            "172.16.0.0",
            "172.31.255.255",
            "192.168.3.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "fe80::1",
            "fc00::1",
            "ff00::1",
        ] {
            assert_eq!(matches(ip), 0, "{ip}");
        }
        for ip in [
            "1.1.1.1",
            "8.8.8.8",
            "11.0.0.0",
            "100.128.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.169.0.0",
            "223.255.255.255",
            "2606:4700:4700::1111",
        ] {
            assert_eq!(matches(ip), 1, "{ip}");
        }
    }

    #[test]
    fn elevated_request_is_bounded_and_typed() {
        assert!(read_request(&u32::MAX.to_le_bytes()[..]).is_err());
        let mut req = request();
        let mut raw = serde_json::to_value(&req).unwrap();
        raw["xray"] = json!("/tmp/untrusted");
        assert!(serde_json::from_value::<Request>(raw).is_err());
        req.http = req.socks;
        assert!(req.config("raykoi1").is_err());
        req.http = 80;
        assert!(req.config("raykoi1").is_err());
        req.http = 8080;
        req.rules.direct = "ext:/tmp/bad.dat:rule".into();
        assert!(req.config("raykoi1").is_err());
        assert!(!valid(b"", "invalid"));
        assert!(valid(
            b"",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        ));
    }

    #[test]
    fn tuic_tunnel_uses_sing_box_and_direct_mode_uses_xray() {
        let mut req = request();
        req.link = "tuic://00112233-4455-4677-8899-aabbccddeeff:demo@host.invalid:443".into();
        let config = req.config("raykoi123").unwrap();
        assert_eq!(Core::from_config(&config), Core::SingBox);
        let tun = &config["inbounds"][2];
        assert_eq!(tun["type"], "tun");
        assert_eq!(tun["interface_name"], "raykoi123");
        assert_eq!(tun["route_address"], json!(routes()));
        assert_eq!(tun["dns_mode"], "disabled");
        assert_eq!(config["route"]["auto_detect_interface"], true);
        req.rules.mode = crate::routing::Mode::Direct;
        let direct = req.config("raykoi123").unwrap();
        assert_eq!(Core::from_config(&direct), Core::Xray);
        assert!(!direct.to_string().contains("demo"));
    }

    #[test]
    fn uses_one_core_and_preserves_dns() {
        let mut req = request();
        let cfg = req.config("raykoi7").unwrap();
        let tun = &cfg["inbounds"][2];
        assert_eq!(tun["protocol"], "tun");
        assert_eq!(tun["settings"]["autoOutboundsInterface"], "auto");
        assert!(tun["settings"]["dns"].is_null());
        assert!(tun["settings"]["autoSystemDnsToGateway"].is_null());
        assert_eq!(cfg["outbounds"][0]["protocol"], "vless");
        req.rules.mode = crate::routing::Mode::Direct;
        req.link.clear();
        let cfg = req.config("raykoi7").unwrap();
        assert_eq!(cfg["outbounds"][0]["protocol"], "freedom");
        assert_eq!(cfg["inbounds"][2]["protocol"], "tun");
    }

    #[test]
    #[ignore = "requires Xray 26.12.22 (RAYKOI_TEST_XRAY), config check only"]
    fn xray_accepts_tun_config() {
        use std::process::{Command, Stdio};
        let mut child = Command::new(std::env::var_os("RAYKOI_TEST_XRAY").unwrap())
            .args(["run", "-test", "-format", "json", "-c", "stdin:"])
            .env_remove("XRAY_LOCATION_CONFDIR")
            .env_remove("xray.location.confdir")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let bytes = serde_json::to_vec(&request().config("raykoi123").unwrap()).unwrap();
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        assert!(child.wait().unwrap().success());
    }
}
