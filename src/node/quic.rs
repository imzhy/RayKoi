//! QUIC share links. Only the protocol-specific fields below can enter a core's config.
use super::*;

#[derive(Clone)]
pub(crate) struct Tuic {
    pub(crate) id: Uuid,
    pub(crate) password: String,
    pub(crate) congestion: String,
    pub(crate) relay: String,
    pub(crate) disable_sni: bool,
    pub(crate) zero_rtt: bool,
}

#[derive(Clone)]
pub(crate) struct Hysteria2 {
    pub(crate) auth: String,
    pub(crate) obfs_password: Option<String>,
    pub(crate) gecko: bool,
    pub(crate) hopping_ports: Option<String>,
}

fn parameters(query: &str, tuic: bool) -> Result<Params> {
    let mut params = Params::new();
    for field in query.split('&').filter(|p| !p.is_empty()) {
        let (key, value) = field.split_once('=').context("节点参数缺少等号")?;
        let key = decode(key)?.to_ascii_lowercase().replace('-', "_");
        let key = match key.as_str() {
            "sni" | "server_name" | "servername" => "sni",
            "alpn" => "alpn",
            "security" => "security",
            "insecure" | "allow_insecure" | "allowinsecure" | "skip_cert_verify"
            | "skipcertverify" => "insecure",
            "congestion_control" | "congestion_controller" if tuic => "congestion",
            "udp_relay_mode" if tuic => "relay",
            "zero_rtt_handshake" | "reduce_rtt" if tuic => "zero_rtt",
            "disable_sni" if tuic => "disable_sni",
            "version" if tuic => "version",
            "obfs" if !tuic => "obfs",
            "obfs_password" if !tuic => "obfs_password",
            "mport" if !tuic => "mport",
            _ => bail!("链接包含此版本不支持的节点参数"),
        };
        ensure!(params.insert(key, decode(value)?).is_none(), "节点参数重复");
    }
    ensure!(
        params
            .entry("security")
            .or_insert_with(|| "tls".into())
            .eq_ignore_ascii_case("tls"),
        "QUIC 节点需要 TLS"
    );
    if params.get("alpn").is_none_or(String::is_empty) {
        params.insert("alpn", "h3".into());
    }
    Ok(params)
}

fn flag(value: Option<&String>) -> Result<bool> {
    match value.map(|v| v.to_ascii_lowercase()).as_deref() {
        None | Some("0" | "false") => Ok(false),
        Some("1" | "true") => Ok(true),
        _ => bail!("无效的 TUIC 布尔参数"),
    }
}

impl Tuic {
    fn parse(user: &str, params: &Params) -> Result<Self> {
        ensure!(
            params.get("version").is_none_or(|v| v == "5"),
            "仅支持 TUIC v5"
        );
        let (id, password) = user.split_once(':').context("TUIC 需要 UUID 和密码")?;
        ensure!(!password.is_empty(), "缺少 TUIC 密码");
        let congestion = params.get("congestion").map_or("cubic", String::as_str);
        ensure!(
            matches!(congestion, "cubic" | "bbr" | "new_reno"),
            "不支持该 TUIC 拥塞控制算法"
        );
        let relay = params.get("relay").map_or("native", String::as_str);
        ensure!(
            matches!(relay, "native" | "quic"),
            "无效的 TUIC UDP 转发模式"
        );
        Ok(Self {
            id: uuid(id)?,
            password: password.to_owned(),
            congestion: congestion.to_owned(),
            relay: relay.to_owned(),
            disable_sni: flag(params.get("disable_sni"))?,
            zero_rtt: flag(params.get("zero_rtt"))?,
        })
    }

    pub(super) fn outbound(&self, node: &Node) -> Value {
        let Security::Tls { alpn, .. } = &node.security else {
            unreachable!("TUIC always uses TLS")
        };
        json!({
            "tag": "proxy", "type": "tuic", "server": node.address, "server_port": node.port,
            "uuid": self.id.to_string(), "password": self.password,
            "congestion_control": self.congestion, "udp_relay_mode": self.relay,
            "zero_rtt_handshake": self.zero_rtt,
            "tls": {
                "enabled": true, "insecure": false, "server_name": node.sni,
                "alpn": alpn, "disable_sni": self.disable_sni
            }
        })
    }
}

fn port(value: &str) -> Result<u16> {
    ensure!(value.bytes().all(|c| c.is_ascii_digit()), "服务器端口无效");
    value
        .parse::<u16>()
        .ok()
        .filter(|p| *p != 0)
        .context("服务器端口无效")
}

fn validate_ports(ports: &str) -> Result<()> {
    for item in ports.split(',') {
        if let Some((start, end)) = item.split_once('-') {
            ensure!(port(start)? <= port(end)?, "端口范围无效");
        } else {
            port(item)?;
        }
    }
    Ok(())
}

impl Hysteria2 {
    fn parse(auth: String, ports: &str, params: &Params) -> Result<Self> {
        let obfs = params.get("obfs").map_or("", String::as_str);
        let password = params.get("obfs_password");
        ensure!(
            matches!(obfs, "" | "none" | "salamander" | "gecko"),
            "不支持该 Hysteria2 混淆类型"
        );
        if matches!(obfs, "salamander" | "gecko") {
            ensure!(
                password.is_some_and(|p| !p.is_empty()),
                "缺少 Hysteria2 混淆密码"
            );
        } else {
            ensure!(password.is_none(), "缺少 Hysteria2 混淆类型");
        }
        let hopping_ports = if ports.contains([',', '-']) {
            ensure!(!params.contains_key("mport"), "重复指定跳跃端口");
            Some(ports.to_owned())
        } else {
            params.get("mport").cloned()
        };
        if let Some(ports) = &hopping_ports {
            validate_ports(ports)?;
        }
        Ok(Self {
            auth,
            obfs_password: password.cloned(),
            gecko: obfs == "gecko",
            hopping_ports,
        })
    }

    pub(super) fn stream(&self) -> Value {
        let mut stream = json!({
            "network": "hysteria",
            "hysteriaSettings": {"version": 2, "auth": self.auth}
        });
        let mut masks = Vec::new();
        if let Some(password) = &self.obfs_password {
            let mut settings = json!({"password": password});
            if self.gecko {
                settings["packetSize"] = "512-1200".into();
            }
            masks.push(json!({"type":"salamander","settings":settings}));
        }
        if let Some(ports) = &self.hopping_ports {
            // The pinned Xray reads port hopping as a UDP mask. Its old
            // quicParams.udpHop field is silently ignored by this version.
            masks.push(json!({
                "type":"udphop",
                "settings":{"mode":"intervallocal,intervalremote","remotePorts":ports,"interval":30}
            }));
        }
        if !masks.is_empty() {
            stream["finalmask"]["udp"] = Value::Array(masks);
        }
        stream
    }
}

pub(super) fn parse(protocol: &str, body: &str) -> Result<Node> {
    let tuic = protocol == "tuic";
    let (body, remark) = body.split_once('#').unwrap_or((body, ""));
    let (authority, query) = body.split_once('?').unwrap_or((body, ""));
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    ensure!(
        !authority.contains('/'),
        "QUIC 节点不支持路径，凭据中的特殊字符需转义"
    );
    let (user, endpoint) = authority.split_once('@').unwrap_or(("", authority));
    let user = decode(user)?;
    // Hysteria2 supports a list of ports in the authority, outside the URL
    // crate's single-port grammar. Preserve the brackets around IPv6 literals.
    let (host, ports) = match endpoint.rsplit_once(':') {
        Some((host, ports)) if !endpoint.ends_with(']') => (host, ports),
        _ if tuic => bail!("缺少 TUIC 服务器端口"),
        _ => (endpoint, "443"),
    };
    ensure!(
        !host.contains(':') || host.starts_with('['),
        "IPv6 地址需要方括号"
    );
    let address = server_name(&decode(host)?)?;
    let params = parameters(query, tuic)?;
    let (auth, port) = if tuic {
        (Auth::Tuic(Tuic::parse(&user, &params)?), port(ports)?)
    } else {
        let first = ports.split([',', '-']).next().unwrap_or_default();
        (
            Auth::Hysteria2(Hysteria2::parse(user, ports, &params)?),
            port(first)?,
        )
    };
    build(auth, address, port, decode(remark)?, params)
}
