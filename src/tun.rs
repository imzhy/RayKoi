//! One user-authorized, short-lived helper owns the TUN adapter and selected core.
//! No system proxy, DNS or persistent routes are changed by the GUI.
//! The helper accepts a bounded typed request, never an executable, a path,
//! a command line, or a raw core configuration.

mod meter;

#[cfg(target_os = "linux")]
#[path = "tun/linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "tun/windows.rs"]
mod platform;

use crate::{
    Ports,
    engine::{Core, Engine},
    monitor::{
        Usage,
        routes::{Local, Routes},
    },
    routing::Rules,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener},
    path::Path,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const HELPER: &str = "--tun-helper";
const MAX_REQUEST: usize = 1024 * 1024;
const READY: u8 = 1;
const SAMPLE: u8 = 2;
const MAX_REPORT: usize = 2 * 1024 * 1024;
const POLL: Duration = Duration::from_millis(100);
#[cfg(windows)]
const STARTUP_WAIT: Duration =
    crate::engine::WINDOWS_TUN_TIMEOUT.saturating_add(Duration::from_secs(20));
#[cfg(not(windows))]
const STARTUP_WAIT: Duration = Duration::from_secs(30);

// A positive PID is the original success response. On failure send zero
// and a fixed stage code. Never forward core logs or configuration errors
// from the elevated process, as they may contain the node credentials.
mod startup {
    use super::*;

    pub const CONFIG: u8 = 1;
    pub const DIRECTORY: u8 = 2;
    pub const FILES: u8 = 3;
    pub const PREPARE: u8 = 4;
    pub const PORTS: u8 = 5;
    pub const CORE: u8 = 6;
    pub const ADAPTER: u8 = 7;
    pub const TIMEOUT: u8 = 8;

    pub fn step<T>(out: &mut dyn Write, code: u8, result: Result<T>) -> Result<T> {
        if result.is_err() {
            out.write_all(&[0, 0, 0, 0, code])?;
            out.flush()?;
        }
        result
    }

    pub fn read(input: &mut dyn Read, core: Core) -> Result<u32> {
        let mut bytes = [0; 4];
        input
            .read_exact(&mut bytes)
            .context("TUN 辅助进程未返回启动结果")?;
        let pid = u32::from_le_bytes(bytes);
        if pid != 0 {
            return Ok(pid);
        }
        let mut code = [0];
        input.read_exact(&mut code).context("TUN 启动状态不完整")?;
        let detail = match code[0] {
            CONFIG => "配置校验失败，请检查节点和分流规则",
            DIRECTORY => "无法创建受保护的临时目录，请检查权限和磁盘空间",
            FILES => "运行文件缺失或校验失败，请完整解压发行包",
            PREPARE => "无法准备虚拟网卡，请检查网卡名称冲突和运行权限",
            PORTS => "本地端口已被占用，请重试",
            CORE if cfg!(windows) => {
                "内核启动失败，请检查 Wintun 驱动安装记录（Windows\\INF\\setupapi.dev.log）"
            }
            CORE => "内核启动失败，请检查 TUN 设备权限和临时目录执行权限",
            ADAPTER => "虚拟网卡未就绪，请检查驱动和路由冲突",
            TIMEOUT => "等待内核启动超时，请检查驱动安装进度",
            _ => "无法识别辅助进程返回的状态",
        };
        anyhow::bail!("{} TUN：{detail}", core.name())
    }
}

#[derive(Default, Serialize, Deserialize)]
pub struct Reading {
    pub up: u64,
    pub down: u64,
    pub usage: Usage,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local: Vec<(Local, bool)>,
}

type Reply = mpsc::Sender<Option<Reading>>;

// The existing private pipe is synchronous on Windows. After the startup
// handshake exactly one side writes at a time. Closing requests drops *both*
// GUI handles so EOF still stops the helper on quit or a GUI crash.
fn query(input: &mut dyn Read, output: &mut dyn Write) -> Result<Option<Reading>> {
    output.write_all(&[SAMPLE])?;
    output.flush()?;
    let mut len = [0; 4];
    input.read_exact(&mut len)?;
    let size = u32::from_le_bytes(len) as usize;
    ensure!(size <= MAX_REPORT, "TUN 统计数据过大");
    let mut bytes = vec![0; size];
    input.read_exact(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn respond(mut channel: Channel, mut sample: impl FnMut() -> Option<Reading>) -> Result<()> {
    let mut cmd = [0];
    while channel.input.read_exact(&mut cmd).is_ok() && cmd == [SAMPLE] {
        let bytes = serde_json::to_vec(&sample())?;
        ensure!(bytes.len() <= MAX_REPORT, "TUN 统计数据过大");
        channel
            .output
            .write_all(&(bytes.len() as u32).to_le_bytes())?;
        channel.output.write_all(&bytes)?;
        channel.output.flush()?;
    }
    Ok(())
}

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
fn routes(ipv6: bool) -> Vec<String> {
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
    let mut result = Vec::new();
    if ipv6 {
        result.push("2000::/3".to_owned());
    }
    visit(0, 0, &mut result);
    result
}

fn adapter(pid: u32) -> String {
    format!("raykoi{pid}")
}

impl Request {
    fn config(&self, name: &str, native_ipv6: bool) -> Result<Value> {
        ensure!(
            self.socks >= 1024 && self.http >= 1024 && self.socks != self.http,
            "TUN 需要两个不同的非特权端口（1024–65535）"
        );
        let ports = Ports {
            socks: self.socks,
            http: self.http,
        };
        let mut config = self.rules.config(ports, &self.link)?;
        // With direct routes, advertising IPv6 on an IPv4-only uplink can
        // complete the app's TCP handshake locally, then fail the real dial.
        // In global proxy mode the remote node can still reach IPv6.
        let ipv6 = native_ipv6 || self.rules.mode == crate::routing::Mode::Proxy;
        let mut addresses = vec!["198.18.0.1/30"];
        if ipv6 {
            addresses.push("fd73:6c69:6e6b::1/126");
        }
        let routes = routes(ipv6);
        if Core::from_config(&config) == Core::SingBox {
            crate::routing::append_sing_box_tun(&mut config, name, &addresses, routes)?;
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
                    "gateway": addresses,
                    "autoSystemRoutingTable": routes,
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
    control: Option<mpsc::SyncSender<Reply>>,
    pid: u32,
}

impl Session {
    pub fn start(link: &str, reserved: [TcpListener; 2], rules: &Rules) -> Result<Self> {
        let request = Request {
            link: link.to_owned(),
            socks: reserved[0].local_addr()?.port(),
            http: reserved[1].local_addr()?.port(),
            rules: rules.clone(),
        };
        // Validate before prompting. The helper always repeats validation.
        let core = Core::from_config(&request.config("raykoi0", true)?);
        let data = serde_json::to_vec(&request)?;
        ensure!(data.len() <= MAX_REQUEST, "TUN 配置过大");
        let (process, mut channel) = platform::launch()?;
        let (control, requests) = mpsc::sync_channel::<Reply>(1);
        let mut session = Self {
            process,
            control: Some(control),
            pid: 0,
        };

        // Do not send the request before authorization. In particular, late
        // approval after the timeout must not start a tunnel without its GUI.
        let (tx, rx) = mpsc::channel();
        // Synchronous Windows pipe handles serialize reads and writes even
        // across duplicates. Do not wait for the PID until the request is sent.
        let (sent, resume) = mpsc::channel::<Box<dyn Write + Send>>();
        thread::Builder::new()
            .name("tun-status".into())
            .spawn(move || {
                let mut ready = [0];
                if channel.input.read_exact(&mut ready).is_ok()
                    && ready == [READY]
                    && tx.send(Ok(0)).is_ok()
                    && let Ok(mut writer) = resume.recv()
                {
                    let pid = startup::read(&mut channel.input, core);
                    let started = pid.is_ok();
                    if tx.send(pid).is_ok() && started {
                        while let Ok(reply) = requests.recv() {
                            let Ok(data) = query(&mut channel.input, &mut writer) else {
                                break;
                            };
                            let _ = reply.send(data);
                        }
                    }
                }
            })?;
        rx.recv_timeout(Duration::from_secs(90))
            .context("TUN 未授权或辅助进程未就绪")??;
        // Keep the private ports reserved for the whole authorization prompt.
        drop(reserved);
        let mut writer = channel.output;
        writer.write_all(&(data.len() as u32).to_le_bytes())?;
        writer.write_all(&data)?;
        writer.flush()?;
        sent.send(writer)
            .map_err(|_| anyhow::anyhow!("TUN 握手中断"))?;
        session.pid = rx.recv_timeout(STARTUP_WAIT).map_err(|err| match err {
            mpsc::RecvTimeoutError::Timeout => anyhow::anyhow!("等待 TUN 辅助进程启动超时"),
            mpsc::RecvTimeoutError::Disconnected => anyhow::anyhow!("TUN 辅助进程启动时意外退出"),
        })??;
        session.poll()?;
        Ok(session)
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn sample(&self) -> Option<Reading> {
        let (tx, rx) = mpsc::channel();
        self.control.as_ref()?.try_send(tx).ok()?;
        rx.recv_timeout(Duration::from_secs(2)).ok().flatten()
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
    use startup::step;
    channel.output.write_all(&[READY])?;
    channel.output.flush()?;
    let out = &mut channel.output;
    let request = step(out, startup::CONFIG, read_request(&mut channel.input))?;
    let name = adapter(std::process::id());
    // Determine the route scope in the helper after authorization and before
    // the adapter exists. The caller cannot supply its own route selection.
    #[cfg(windows)]
    let native_ipv6 = platform::has_ipv6_route();
    #[cfg(not(windows))]
    let native_ipv6 = true;
    let mut config = step(out, startup::CONFIG, request.config(&name, native_ipv6))?;
    let core = Core::from_config(&config);
    let reserved = step(
        out,
        startup::PORTS,
        Engine::reserve(request.socks, request.http),
    )?;
    let temp = step(out, startup::DIRECTORY, platform::staging_dir())?;
    step(
        out,
        startup::FILES,
        stage(temp.path(), core, request.rules.needs_geo()),
    )?;
    step(out, startup::PREPARE, platform::prepare(&name))?;
    let routes = Routes::helper();
    let started = Engine::start_metered(
        &temp.path().join(core.file()),
        &mut config,
        reserved,
        routes.clone(),
    );
    let code = if started
        .as_ref()
        .is_err_and(|e| e.is::<crate::engine::StartupTimeout>())
    {
        startup::TIMEOUT
    } else {
        startup::CORE
    };
    let mut engine = step(out, code, started)?;
    let result = (|| -> Result<()> {
        // The local listeners alone do not prove the adapter exists.
        let end = Instant::now() + Duration::from_secs(5);
        while platform::totals(&name).is_none() {
            step(&mut channel.output, startup::CORE, engine.poll())?;
            if Instant::now() >= end {
                return step(
                    &mut channel.output,
                    startup::ADAPTER,
                    Err(anyhow::anyhow!("TUN 网卡未就绪")),
                );
            }
            thread::sleep(POLL);
        }
        let meter = (request.rules.mode != crate::routing::Mode::Direct)
            .then(|| meter::Meter::start(&name, routes.clone()));
        channel.output.write_all(&engine.pid().to_le_bytes())?;
        channel.output.flush()?;
        // Only a fixed one-byte sample command is accepted. EOF, unexpected
        // input and pipe errors stop the core. Never block child supervision.
        let (closed, stop) = mpsc::channel();
        thread::Builder::new()
            .name("tun-control".into())
            .spawn(move || {
                let _ = respond(channel, || {
                    let mut reading = meter.as_ref().map(meter::Meter::sample).unwrap_or_default();
                    reading.local = routes.take_local();
                    Some(reading)
                });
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
        let nets: Vec<ipnet::IpNet> = routes(true).iter().map(|s| s.parse().unwrap()).collect();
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
    fn startup_reply_distinguishes_stages_without_forwarding_secrets() {
        let mut pid = &1234u32.to_le_bytes()[..];
        assert_eq!(startup::read(&mut pid, Core::Xray).unwrap(), 1234);
        for (code, detail) in [
            (startup::CONFIG, "配置校验"),
            (startup::DIRECTORY, "临时目录"),
            (startup::FILES, "运行文件"),
            (startup::PREPARE, "准备虚拟网卡"),
            (startup::PORTS, "端口"),
            (startup::CORE, "内核启动失败"),
            (startup::TIMEOUT, "超时"),
            (startup::ADAPTER, "网卡未就绪"),
        ] {
            let mut output = Vec::new();
            let error = Err::<(), _>(anyhow::anyhow!("secret"));
            assert!(startup::step(&mut output, code, error).is_err());
            assert_eq!(output, [0, 0, 0, 0, code]);
            let message = startup::read(&mut output.as_slice(), Core::Xray)
                .unwrap_err()
                .to_string();
            assert!(message.contains(detail) && !message.contains("secret"));
        }
        assert!(startup::read(&mut &[0u8; 4][..], Core::Xray).is_err());
        assert!(startup::read(&mut &[][..], Core::Xray).is_err());
    }

    #[test]
    fn sample_protocol_round_trips_and_bounds_the_report() {
        #[derive(Clone, Default)]
        struct Output(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl Write for Output {
            fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(data);
                Ok(data.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let out = Output::default();
        let channel = Channel {
            input: Box::new(std::io::Cursor::new([SAMPLE, SAMPLE, 9, SAMPLE])),
            output: Box::new(out.clone()),
        };
        let mut calls = 0;
        respond(channel, || {
            calls += 1;
            let mut usage = Usage::default();
            usage.record("browser", "www.example.org", 5, 9);
            (calls == 1).then_some(Reading {
                up: 5,
                down: 9,
                usage,
                local: vec![(Local::Socks(30000), true), (Local::Http(31000), false)],
            })
        })
        .unwrap();
        assert_eq!(calls, 2);
        let mut stream = std::io::Cursor::new(out.0.lock().unwrap().clone());
        let mut cmd = vec![];
        let reply = query(&mut stream, &mut cmd).unwrap().unwrap();
        assert_eq!(reply.usage.apps["browser"], (5, 9));
        assert_eq!(reply.usage.sites["www.example.org"], (5, 9));
        assert_eq!(
            reply.local,
            [(Local::Socks(30000), true), (Local::Http(31000), false)]
        );
        assert!(query(&mut stream, &mut cmd).unwrap().is_none());
        assert_eq!(cmd, [SAMPLE, SAMPLE]);
        assert!(query(&mut &u32::MAX.to_le_bytes()[..], &mut cmd).is_err());
        assert!(query(&mut &[12, 0, 0, 0, 0][..], &mut cmd).is_err());
    }

    #[test]
    fn elevated_request_is_bounded_and_typed() {
        assert!(read_request(&u32::MAX.to_le_bytes()[..]).is_err());
        let mut req = request();
        let mut raw = serde_json::to_value(&req).unwrap();
        raw["xray"] = json!("/tmp/untrusted");
        assert!(serde_json::from_value::<Request>(raw).is_err());
        req.http = req.socks;
        assert!(req.config("raykoi1", true).is_err());
        req.http = 80;
        assert!(req.config("raykoi1", true).is_err());
        req.http = 8080;
        req.rules.direct = "ext:/tmp/bad.dat:rule".into();
        assert!(req.config("raykoi1", true).is_err());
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
        let config = req.config("raykoi123", true).unwrap();
        assert_eq!(Core::from_config(&config), Core::SingBox);
        let tun = &config["inbounds"][2];
        assert_eq!(tun["type"], "tun");
        assert_eq!(tun["interface_name"], "raykoi123");
        assert_eq!(tun["route_address"], json!(routes(true)));
        assert_eq!(tun["dns_mode"], "disabled");
        assert_eq!(config["route"]["auto_detect_interface"], true);
        req.rules.mode = crate::routing::Mode::Direct;
        let direct = req.config("raykoi123", true).unwrap();
        assert_eq!(Core::from_config(&direct), Core::Xray);
        assert!(!direct.to_string().contains("demo"));
    }

    #[test]
    fn ipv4_only_uplink_does_not_advertise_unusable_direct_ipv6() {
        use crate::routing::Mode;
        let mut req = request();
        let tuic = "tuic://00112233-4455-4677-8899-aabbccddeeff:demo@host.invalid:443";
        for link in [req.link.clone(), tuic.to_owned()] {
            req.link = link;
            for mode in [Mode::China, Mode::Rules, Mode::Direct, Mode::Proxy] {
                req.rules.mode = mode;
                let v4 = req.config("raykoi7", false).unwrap();
                let mut dual = req.config("raykoi7", true).unwrap();
                if mode == Mode::Proxy {
                    // The proxy node can provide IPv6 even on IPv4-only Wi-Fi.
                    assert_eq!(v4, dual);
                    continue;
                }
                let (address, route) = match Core::from_config(&v4) {
                    Core::Xray => (
                        "/inbounds/2/settings/gateway",
                        "/inbounds/2/settings/autoSystemRoutingTable",
                    ),
                    Core::SingBox => ("/inbounds/2/address", "/inbounds/2/route_address"),
                };
                assert_eq!(
                    dual.pointer(address).unwrap(),
                    &json!(["198.18.0.1/30", "fd73:6c69:6e6b::1/126"])
                );
                assert_eq!(v4.pointer(address).unwrap(), &json!(["198.18.0.1/30"]));
                assert_eq!(dual.pointer(route).unwrap()[0], "2000::/3");
                assert!(
                    v4.pointer(route)
                        .unwrap()
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|r| !r.as_str().unwrap().contains(':'))
                );
                // The IPv4 prefixes, DNS, routing rules and outbounds must
                // remain identical, including China and custom rules.
                dual.pointer_mut(route)
                    .unwrap()
                    .as_array_mut()
                    .unwrap()
                    .remove(0);
                *dual.pointer_mut(address).unwrap() = v4.pointer(address).unwrap().clone();
                assert_eq!(v4, dual);
            }
        }
    }

    #[test]
    fn uses_one_core_and_preserves_dns() {
        let mut req = request();
        let cfg = req.config("raykoi7", true).unwrap();
        let tun = &cfg["inbounds"][2];
        assert_eq!(tun["protocol"], "tun");
        assert_eq!(tun["settings"]["autoOutboundsInterface"], "auto");
        assert!(tun["settings"]["dns"].is_null());
        assert!(tun["settings"]["autoSystemDnsToGateway"].is_null());
        assert_eq!(cfg["outbounds"][0]["protocol"], "vless");
        req.rules.mode = crate::routing::Mode::Direct;
        req.link.clear();
        let cfg = req.config("raykoi7", true).unwrap();
        assert_eq!(cfg["outbounds"][0]["protocol"], "freedom");
        assert_eq!(cfg["inbounds"][2]["protocol"], "tun");
    }

    #[test]
    #[ignore = "requires Xray 26.12.22 (RAYKOI_TEST_XRAY), config check only"]
    fn xray_accepts_tun_config() {
        use crate::routing::Mode;
        use std::process::{Command, Stdio};
        let binary = std::env::var_os("RAYKOI_TEST_XRAY").unwrap();
        let mut req = request();
        for (mode, ipv6) in [
            (Mode::Proxy, true),
            (Mode::Rules, false),
            (Mode::China, false),
            (Mode::China, true),
        ] {
            if mode == Mode::China && !Path::new(&binary).with_file_name("geoip.dat").exists() {
                continue;
            }
            req.rules.mode = mode;
            let mut child = Command::new(&binary)
                .args(["run", "-test", "-format", "json", "-c", "stdin:"])
                .env_remove("XRAY_LOCATION_CONFDIR")
                .env_remove("xray.location.confdir")
                .env("XRAY_LOCATION_ASSET", Path::new(&binary).parent().unwrap())
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            let bytes = serde_json::to_vec(&req.config("raykoi123", ipv6).unwrap()).unwrap();
            child.stdin.take().unwrap().write_all(&bytes).unwrap();
            assert!(child.wait().unwrap().success());
        }
    }
}
