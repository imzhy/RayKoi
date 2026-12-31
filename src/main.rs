#![cfg_attr(all(windows, feature = "desktop"), windows_subsystem = "windows")]

#[cfg(feature = "desktop")]
mod autostart;
#[cfg(feature = "desktop")]
mod catalog;
mod engine;
#[cfg(feature = "desktop")]
mod http_client;
#[cfg(feature = "desktop")]
mod i18n;
#[cfg(feature = "desktop")]
mod icon;
mod lifetime;
#[cfg(all(target_os = "linux", feature = "desktop"))]
mod linux_renderer;
#[cfg(feature = "desktop")]
mod monitor;
mod node;
#[cfg(feature = "desktop")]
mod probe;
#[cfg(feature = "desktop")]
mod routing;
#[cfg(feature = "desktop")]
mod service;
#[cfg(feature = "desktop")]
mod store;
#[cfg(feature = "desktop")]
mod subscription;
#[cfg(feature = "desktop")]
mod system_proxy;
#[cfg(feature = "desktop")]
mod transfer;
#[cfg(feature = "desktop")]
mod tray;
#[cfg(feature = "desktop")]
mod tun;
#[cfg(feature = "desktop")]
mod ui;
#[cfg(all(target_os = "linux", feature = "desktop"))]
mod uninstall;
#[cfg(feature = "desktop")]
mod update;
#[cfg(feature = "desktop")]
mod watcher;

use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{self, BufRead, Read, Write},
    sync::mpsc,
    thread,
    time::Duration,
};

#[derive(Clone, Copy)]
struct Ports {
    socks: u16,
    http: u16,
}

impl Ports {
    fn start(self, node: &node::Node, ca: Option<&std::path::Path>) -> Result<engine::Engine> {
        let mut config = node::config(node, self.socks, self.http);
        let core = engine::Core::from_config(&config);
        let binary = core.resolve()?;
        // Only the local stdio caller can select an isolated CA. Never accept
        // trust material from a subscription or from the clipboard.
        if let Some(path) = ca {
            ensure!(
                config["outbounds"][0]["streamSettings"]["security"] == "tls"
                    || config["outbounds"][0]["tls"]["enabled"] == true,
                "--ca-file 需要 TLS 节点"
            );
            let mut pem = String::new();
            std::fs::File::open(path)
                .context("无法读取指定 CA")?
                .take(65537)
                .read_to_string(&mut pem)
                .context("无法读取 PEM 证书")?;
            ensure!(
                pem.len() <= 65536
                    && pem.trim().starts_with("-----BEGIN CERTIFICATE-----")
                    && pem.trim().ends_with("-----END CERTIFICATE-----")
                    && !pem.contains("PRIVATE KEY"),
                "需要 PEM 格式的 CA 公钥证书"
            );
            let outbound = &mut config["outbounds"][0];
            match core {
                engine::Core::Xray => {
                    let tls = &mut outbound["streamSettings"]["tlsSettings"];
                    tls["useSystemCA"] = false.into();
                    tls["disableSystemRoot"] = true.into();
                    tls["certificates"] = serde_json::json!([{
                        "usage": "verify", "certificate": pem.lines().collect::<Vec<_>>()
                    }]);
                }
                engine::Core::SingBox => outbound["tls"]["certificate"] = pem.into(),
            }
        }
        engine::Engine::start(&binary, &config, self.socks, self.http)
    }
}

fn main() {
    #[cfg(feature = "desktop")]
    if tun::dispatch() {
        return;
    }
    if let Err(err) = run() {
        fatal(&err.to_string());
    }
}

fn fatal(message: &str) -> ! {
    eprintln!("RayKoi: {message}");
    #[cfg(all(windows, feature = "desktop"))]
    if !std::env::args_os()
        .any(|a| a == "--stdio" || a == "--proxy-watch" || a == "--purge-local-data")
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
        let msg: Vec<u16> = message.encode_utf16().chain(Some(0)).collect();
        // Both strings are NUL-terminated and live until the dialog closes.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                msg.as_ptr(),
                windows_sys::w!("RayKoi — 启动失败"),
                MB_ICONERROR,
            );
        }
    }
    std::process::exit(1);
}

fn run() -> Result<()> {
    #[cfg(all(target_os = "linux", feature = "desktop"))]
    if std::env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("--uninstall")])
    {
        return uninstall::run();
    }
    #[cfg(all(windows, feature = "desktop"))]
    if std::env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("--purge-local-data")])
    {
        ensure!(
            update::installed_copy(&std::env::current_exe()?),
            "请通过 RayKoi 卸载向导清理本地数据"
        );
        return store::uninstall(false, || Ok(()));
    }
    #[cfg(feature = "desktop")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == "--apply-update")
    {
        return update::apply_update();
    }
    #[cfg(feature = "desktop")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == "--proxy-watch")
    {
        return watcher::run();
    }
    let mut ports = Ports {
        socks: 10808,
        http: 10809,
    };
    let mut stdio = false;
    let mut ca = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--stdio") => stdio = true,
            Some("--ca-file") => {
                ca = Some(std::path::PathBuf::from(
                    args.next().context("未指定 CA 路径")?,
                ))
            }
            Some("--http-port" | "--socks-port") => {
                let port = args
                    .next()
                    .and_then(|s| s.to_str()?.parse::<u16>().ok())
                    .filter(|&p| p > 0)
                    .context("端口必须在 1 到 65535 之间")?;
                if arg == "--http-port" {
                    ports.http = port
                } else {
                    ports.socks = port
                }
            }
            Some("--help" | "-h") => {
                println!(
                    "raykoi [--socks-port 10808] [--http-port 10809] [--stdio [--ca-file ROOT.pem]]\n--stdio: read one VLESS, VMess, Trojan, Shadowsocks, TUIC or Hysteria2 URI from stdin, stop on EOF.\n--ca-file: trust only this private CA for this process."
                );
                return Ok(());
            }
            _ => bail!("未知选项。请通过剪贴板或 --stdio 导入节点。"),
        }
    }
    ensure!(ports.http != ports.socks, "SOCKS5 和 HTTP 端口不能相同");
    if stdio {
        return serve(ports, ca.as_deref());
    }
    ensure!(ca.is_none(), "--ca-file 仅用于 --stdio 模式");
    #[cfg(all(target_os = "linux", feature = "desktop"))]
    linux_renderer::prepare()?;
    #[cfg(feature = "desktop")]
    return ui::run(ports);
    #[cfg(not(feature = "desktop"))]
    bail!("请使用 --stdio 启动命令行版本")
}

/// The caller owns the lifetime of the proxy via the pipe. Never pass a URI
/// through argv, and don't echo credentials in success or error messages.
fn serve(ports: Ports, ca: Option<&std::path::Path>) -> Result<()> {
    let mut line = String::new();
    io::stdin()
        .lock()
        .take(16 * 1024 + 2)
        .read_line(&mut line)?;
    ensure!(line.ends_with('\n'), "需要一行带换行符的节点链接");
    let mut engine = ports.start(&node::parse(&line)?, ca)?;
    drop(line);
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("parent-pipe".into())
        .spawn(move || {
            let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
            let _ = tx.send(());
        })?;
    writeln!(
        io::stdout(),
        "READY socks=127.0.0.1:{} http=127.0.0.1:{} pid={}",
        ports.socks,
        ports.http,
        engine.pid()
    )?;
    io::stdout().flush()?;
    while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(Duration::from_millis(300)) {
        engine.poll()?;
    }
    engine.stop();
    Ok(())
}
