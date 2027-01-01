//! Share links -> validated endpoint -> Xray or sing-box configuration.
mod quic;
mod shadowsocks;
mod vmess;

#[cfg(test)]
mod protocol_tests;

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose};
use percent_encoding::percent_decode_str;
use serde_json::{Value, json};
use std::{collections::HashMap, net::Ipv6Addr};
use url::{Host, Url};
use uuid::Uuid;

// Do not derive Debug/Serialize. IDs, passwords and paths can be credentials.
#[derive(Clone)]
pub struct Node {
    pub name: String,
    pub address: String,
    pub port: u16,
    pub path: String,
    pub host: String,
    pub sni: String,
    pub(crate) auth: Auth,
    pub(crate) security: Security,
    pub(crate) websocket: bool,
}

#[derive(Clone)]
pub(crate) enum Auth {
    Vless { id: Uuid, flow: String },
    Vmess { id: Uuid, cipher: String },
    Trojan { password: String },
    Shadowsocks { method: String, password: String },
    Tuic(quic::Tuic),
    Hysteria2(quic::Hysteria2),
}

#[derive(Clone)]
pub(crate) enum Security {
    None,
    Tls {
        fingerprint: String,
        alpn: Vec<String>,
    },
    Reality {
        fingerprint: String,
        key: String,
        sid: String,
        spider: String,
    },
}

impl Node {
    // Xray implements Hysteria v2 as both an outbound and a transport.
    // Prefer it for every supported protocol shared by the two cores.
    pub fn uses_sing_box(&self) -> bool {
        matches!(self.auth, Auth::Tuic(_))
    }

    pub fn protocol(&self) -> &'static str {
        match self.auth {
            Auth::Vless { .. } => "vless",
            Auth::Vmess { .. } => "vmess",
            Auth::Trojan { .. } => "trojan",
            Auth::Shadowsocks { .. } => "shadowsocks",
            Auth::Tuic(_) => "tuic",
            Auth::Hysteria2(_) => "hysteria2",
        }
    }

    #[cfg(any(feature = "desktop", test))]
    pub fn label(&self) -> String {
        let protocol = match self.auth {
            Auth::Vless { .. } => "VLESS",
            Auth::Vmess { .. } => "VMess",
            Auth::Trojan { .. } => "Trojan",
            Auth::Shadowsocks { .. } => return "Shadowsocks / TCP+UDP".into(),
            Auth::Tuic(_) => return "TUIC v5 / QUIC / TLS".into(),
            Auth::Hysteria2(_) => return "Hysteria2 / QUIC / TLS".into(),
        };
        let network = if self.websocket { "WS" } else { "TCP" };
        let security = match self.security {
            Security::None => "",
            Security::Tls { .. } => " / TLS",
            Security::Reality { .. } => " / REALITY",
        };
        let flow = if matches!(&self.auth, Auth::Vless{flow,..} if !flow.is_empty()) {
            " / Vision"
        } else {
            ""
        };
        format!("{protocol} / {network}{security}{flow}")
    }

    /// Includes credentials. Only pass this object to the selected core.
    pub fn outbound(&self) -> Value {
        let mut protocol = self.protocol();
        let mut settings = json!({"address": self.address,"port":self.port});
        match &self.auth {
            Auth::Vless { id, flow } => {
                settings["id"] = json!(id.to_string());
                settings["encryption"] = "none".into();
                if !flow.is_empty() {
                    settings["flow"] = json!(flow);
                }
            }
            Auth::Vmess { id, cipher } => {
                settings["id"] = json!(id.to_string());
                settings["security"] = json!(cipher);
            }
            Auth::Trojan { password } => settings["password"] = json!(password),
            Auth::Shadowsocks { method, password } => {
                settings["method"] = json!(method);
                settings["password"] = json!(password);
            }
            Auth::Tuic(tuic) => return tuic.outbound(self),
            Auth::Hysteria2(_) => {
                protocol = "hysteria";
                settings["version"] = 2.into();
            }
        }
        json!({
            "tag":"proxy", "protocol":protocol,
            "settings":settings, "streamSettings":self.stream()
        })
    }

    fn stream(&self) -> Value {
        let mut stream = if let Auth::Hysteria2(hysteria) = &self.auth {
            hysteria.stream()
        } else if self.websocket {
            json!({"network":"ws","wsSettings":{"host":self.host,"path":self.path}})
        } else {
            json!({"network":"tcp"})
        };
        match &self.security {
            Security::None => stream["security"] = "none".into(),
            Security::Tls { fingerprint, alpn } => {
                // Follow the system trust store, including installed enterprise roots.
                stream["security"] = "tls".into();
                let mut tls = json!({"serverName":self.sni,"useSystemCA":true});
                if !fingerprint.is_empty() {
                    tls["fingerprint"] = json!(fingerprint);
                }
                if !alpn.is_empty() {
                    tls["alpn"] = json!(alpn);
                }
                stream["tlsSettings"] = tls;
            }
            Security::Reality {
                fingerprint,
                key,
                sid,
                spider,
            } => {
                stream["security"] = "reality".into();
                stream["realitySettings"] = json!({
                    "serverName":self.sni, "fingerprint":fingerprint,
                    "password":key, "shortId":sid, "spiderX":spider
                });
            }
        }
        stream
    }
}

fn uuid(value: &str) -> Result<Uuid> {
    Uuid::parse_str(value).map_err(|_| anyhow::anyhow!("UUID 无效"))
}

fn b64(value: &str) -> Result<String> {
    let engine = match (value.contains(['-', '_']), value.ends_with('=')) {
        (true, true) => general_purpose::URL_SAFE,
        (true, false) => general_purpose::URL_SAFE_NO_PAD,
        (false, true) => general_purpose::STANDARD,
        (false, false) => general_purpose::STANDARD_NO_PAD,
    };
    let decoded = engine.decode(value).context("节点 Base64 编码无效")?;
    String::from_utf8(decoded).map_err(|_| anyhow::anyhow!("节点内容必须为 UTF-8"))
}

type Params = HashMap<&'static str, String>;

fn decode(raw: &str) -> Result<String> {
    // Share links use percent escaping, not form encoding. Keep literal '+' intact.
    for part in raw.split('%').skip(1) {
        ensure!(
            part.len() >= 2 && part.as_bytes()[..2].iter().all(u8::is_ascii_hexdigit),
            "链接中包含无效的百分号编码"
        );
    }
    let value = percent_decode_str(raw)
        .decode_utf8()
        .context("链接编码必须为 UTF-8")?;
    ensure!(!value.contains(char::is_control), "链接中包含控制字符");
    Ok(value.into_owned())
}

fn parameters(query: &str) -> Result<Params> {
    let mut params = HashMap::new();
    for field in query.split('&').filter(|s| !s.is_empty()) {
        let (key, value) = field.split_once('=').context("节点参数缺少等号")?;
        let key = match decode(key)?.to_ascii_lowercase().as_str() {
            "type" | "network" | "net" => "type",
            "mode" => "mode",
            "security" | "tls" => "security",
            "encryption" => "encryption",
            "flow" => "flow",
            "headertype" => "header",
            "sni" | "servername" | "server_name" => "sni",
            "host" | "wshost" | "ws-host" => "host",
            "path" | "wspath" | "ws-path" => "path",
            "fp" | "fingerprint" => "fp",
            "alpn" => "alpn",
            "pbk" | "publickey" => "pbk",
            "sid" | "shortid" => "sid",
            "spx" | "spiderx" => "spx",
            "allowinsecure" | "insecure" | "skipcertverify" | "skip-cert-verify" => "insecure",
            _ => bail!("链接包含此版本不支持的节点参数"),
        };
        ensure!(params.insert(key, decode(value)?).is_none(), "节点参数重复");
    }
    Ok(params)
}

// Host::parse handles IDNA and bracketed IPv6. Xray expects a bare IP for the
// destination / TLS name, but an HTTP Host header needs IPv6 brackets.
fn server_name(value: &str) -> Result<String> {
    if let Ok(ip) = value.parse::<Ipv6Addr>() {
        return Ok(ip.to_string());
    }
    ensure!(!value.contains('%'), "服务器地址或 SNI 格式无效");
    match Host::parse(value).context("服务器地址或 SNI 格式无效")? {
        Host::Ipv6(ip) => Ok(ip.to_string()),
        other => Ok(other.to_string()),
    }
}

fn ws_host(value: &str) -> Result<String> {
    if let Ok(ip) = value.parse::<Ipv6Addr>() {
        return Ok(format!("[{ip}]"));
    }
    let (name, suffix) = match value.rsplit_once(':') {
        Some((name, port)) if !value.ends_with(']') => {
            ensure!(
                port.parse::<u16>().is_ok_and(|n| n != 0),
                "WebSocket Host 端口无效"
            );
            (name, &value[name.len()..])
        }
        _ => (value, ""),
    };
    ensure!(!name.contains('%'), "WebSocket Host 格式无效");
    let host = Host::parse(name).context("WebSocket Host 格式无效")?;
    Ok(format!("{host}{suffix}"))
}

pub fn parse(link: &str) -> Result<Node> {
    let link = link.trim();
    ensure!(link.len() <= 16 * 1024, "节点链接过长");
    ensure!(!link.contains(char::is_control), "请一次导入一个节点");
    let (scheme, body) = link.split_once("://").context("请提供完整的节点链接")?;
    match scheme.to_ascii_lowercase().as_str() {
        "ss" => return shadowsocks::parse(body),
        "vmess" => return vmess::parse(body),
        protocol @ ("tuic" | "hy2" | "hysteria2") => return quic::parse(protocol, body),
        "vless" | "trojan" => {}
        _ => bail!("仅支持 VLESS、VMess、Trojan、Shadowsocks、TUIC 或 Hysteria2"),
    }
    let url = Url::parse(link).context("节点地址格式无效")?;
    ensure!(
        url.password().is_none() && matches!(url.path(), "" | "/"),
        "请使用 path 指定 WebSocket 路径，凭据中的特殊字符需转义"
    );
    let address = server_name(&decode(url.host_str().context("缺少服务器地址")?)?)?;
    let port = url.port().filter(|p| *p != 0).context("服务器端口无效")?;
    let mut params = parameters(url.query().unwrap_or_default())?;
    let user = decode(url.username())?;
    let auth = if url.scheme() == "trojan" {
        ensure!(!user.is_empty(), "缺少 Trojan 密码");
        params.entry("security").or_insert_with(|| "tls".into());
        Auth::Trojan { password: user }
    } else {
        ensure!(
            params.remove("encryption").is_none_or(|s| s == "none"),
            "仅支持 VLESS encryption=none"
        );
        Auth::Vless {
            id: uuid(&user)?,
            flow: params.remove("flow").unwrap_or_default(),
        }
    };
    build(
        auth,
        address,
        port,
        decode(url.fragment().unwrap_or_default())?,
        params,
    )
}

fn build(auth: Auth, address: String, port: u16, name: String, params: Params) -> Result<Node> {
    let get = |key| params.get(key).map(String::as_str).unwrap_or_default();
    ensure!(
        !params.contains_key("insecure")
            || matches!(get("insecure").to_ascii_lowercase().as_str(), "0" | "false"),
        "不支持跳过 TLS 证书验证"
    );
    ensure!(
        !params.contains_key("encryption") && get("flow").is_empty(),
        "此协议不支持该加密参数或 flow"
    );
    ensure!(matches!(get("header"), "" | "none"), "不支持该传输头类型");
    let websocket = match get("type").to_ascii_lowercase().as_str() {
        "" | "tcp" | "raw" => false,
        "websocket" | "ws" => true,
        _ => bail!("仅支持 TCP 或 WebSocket 传输"),
    };
    // Some subscription exporters include mode=multi even on VLESS WebSocket
    // links. It has no effect on WebSocket and must not change the transport.
    if let Some(mode) = params.get("mode") {
        ensure!(
            websocket && matches!(auth, Auth::Vless { .. }) && mode == "multi",
            "不支持该传输模式"
        );
    }
    if let Auth::Vless { flow, .. } = &auth {
        ensure!(
            flow.is_empty()
                || (!websocket
                    && matches!(
                        flow.as_str(),
                        "xtls-rprx-vision" | "xtls-rprx-vision-udp443"
                    )),
            "Vision 仅用于 TCP，WebSocket 节点的 flow 必须留空"
        );
    }
    let mode = get("security").to_ascii_lowercase();
    let sni = if matches!(mode.as_str(), "none" | "") {
        String::new()
    } else if get("sni").is_empty() {
        address.clone()
    } else {
        server_name(get("sni"))?
    };
    let security = match mode.as_str() {
        "tls" => {
            let alpn: Vec<_> = get("alpn")
                .split_terminator(',')
                .map(str::to_owned)
                .collect();
            ensure!(
                !get("alpn").ends_with(',')
                    && alpn.iter().all(|p| !p.is_empty()
                        && p.len() <= 255
                        && p.bytes().all(|b| b.is_ascii_graphic())),
                "ALPN 格式无效，请用英文逗号分隔协议"
            );
            Security::Tls {
                fingerprint: get("fp").to_owned(),
                alpn,
            }
        }
        "reality" => {
            ensure!(
                matches!(auth, Auth::Vless { .. }) && !websocket,
                "REALITY 仅用于 VLESS TCP"
            );
            ensure!(
                !get("sni").is_empty() && get("alpn").is_empty(),
                "REALITY 须指定 SNI，不能设置 ALPN"
            );
            let key = get("pbk");
            ensure!(
                general_purpose::URL_SAFE_NO_PAD
                    .decode(key)
                    .is_ok_and(|b| b.len() == 32),
                "REALITY 公钥格式无效"
            );
            let sid = get("sid");
            ensure!(
                sid.len() <= 16
                    && sid.len().is_multiple_of(2)
                    && sid.bytes().all(|b| b.is_ascii_hexdigit()),
                "REALITY shortId 须为不超过 16 位的偶数长度十六进制"
            );
            let spider = if get("spx").is_empty() {
                "/"
            } else {
                get("spx")
            };
            ensure!(spider.starts_with('/'), "REALITY spiderX 必须以 / 开头");
            Security::Reality {
                fingerprint: if get("fp").is_empty() {
                    "chrome".into()
                } else {
                    get("fp").into()
                },
                key: key.to_owned(),
                sid: sid.to_owned(),
                spider: spider.to_owned(),
            }
        }
        "" | "none" if matches!(auth, Auth::Vmess { .. } | Auth::Shadowsocks { .. }) => {
            Security::None
        }
        _ => bail!("VLESS 需要 TLS 或 REALITY，Trojan 需要 TLS"),
    };
    if mode != "reality" {
        ensure!(
            !["sid", "pbk", "spx"].iter().any(|k| params.contains_key(k)),
            "非 REALITY 节点包含 REALITY 参数"
        );
    }
    let (host, path) = if websocket {
        let path = params.get("path").map(String::as_str).unwrap_or("/");
        ensure!(
            path.starts_with('/') && !path.contains('#'),
            "WebSocket 路径无效"
        );
        let host = match get("host") {
            "" if sni.is_empty() => ws_host(&address)?,
            "" => ws_host(&sni)?,
            host => ws_host(host)?,
        };
        (host, path.to_owned())
    } else {
        ensure!(
            get("host").is_empty() && matches!(get("path"), "" | "/"),
            "TCP 节点不支持 WebSocket Host 或路径"
        );
        (String::new(), String::new())
    };
    Ok(Node {
        name: if name.trim().is_empty() {
            address.clone()
        } else {
            name
        },
        address,
        port,
        host,
        path,
        sni,
        auth,
        security,
        websocket,
    })
}

/// Contains credentials. Send directly to the selected core and never log this value.
pub fn config(node: &Node, socks_port: u16, http_port: u16) -> Value {
    if node.uses_sing_box() {
        return json!({
            "log": {"disabled": true},
            "inbounds": [
                {"tag":"socks-in","type":"socks","listen":"127.0.0.1","listen_port":socks_port},
                {"tag":"http-in","type":"http","listen":"127.0.0.1","listen_port":http_port}
            ],
            "outbounds": [node.outbound()]
        });
    }
    json!({
        "log": {"loglevel": "error", "access": "none"},
        "inbounds": [
            {
                "tag": "socks-in", "listen": "127.0.0.1", "port": socks_port,
                "protocol": "socks", "settings": {"auth": "noauth", "udp": true}
            },
            {
                "tag": "http-in", "listen": "127.0.0.1", "port": http_port,
                "protocol": "http", "settings": {}
            }
        ],
        "outbounds": [node.outbound()]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "00112233-4455-4677-8899-aabbccddeeff";

    #[test]
    fn separates_destination_sni_host_and_preserves_encoded_path() {
        let node = parse(&format!(
            "vless://{ID}@127.0.0.1:8443?type=ws&security=tls&encryption=none&flow=\
             &host=edge.example.org%3A443&sni=cert.example.org&path=%2Fa+b%3Fed%3D1024\
             &fp=chrome&alpn=h2%2Chttp%2F1.1#%E8%8A%82%E7%82%B9%20A"
        ))
        .unwrap();
        assert_eq!(node.name, "节点 A");
        let cfg = config(&node, 1080, 8080);
        let out = &cfg["outbounds"][0];
        assert_eq!(cfg["outbounds"].as_array().unwrap().len(), 1);
        assert_eq!(
            out["settings"],
            json!({
                "address": "127.0.0.1", "port": 8443, "id": ID, "encryption": "none"
            })
        );
        let stream = &out["streamSettings"];
        assert_eq!(stream["network"], "ws");
        assert_eq!(stream["security"], "tls");
        assert_eq!(
            stream["wsSettings"],
            json!({
                "host": "edge.example.org:443", "path": "/a+b?ed=1024"
            })
        );
        assert_eq!(
            stream["tlsSettings"],
            json!({
                "serverName": "cert.example.org", "useSystemCA": true, "fingerprint": "chrome",
                "alpn": ["h2", "http/1.1"]
            })
        );
        for (i, proto, port) in [(0, "socks", 1080), (1, "http", 8080)] {
            assert_eq!(cfg["inbounds"][i]["listen"], "127.0.0.1");
            assert_eq!(cfg["inbounds"][i]["protocol"], proto);
            assert_eq!(cfg["inbounds"][i]["port"], port);
        }
    }

    #[test]
    fn accepts_aliases_and_ipv6() {
        let link = format!("vless://{ID}@[::1]:443?network=websocket&security=tls");
        let node = parse(&link).unwrap();
        assert_eq!(node.address, "::1");
        assert_eq!(node.sni, "::1");
        assert_eq!(node.host, "[::1]");
        assert_eq!(node.path, "/");
        let node = parse(&format!(
            "{link}&serverName=test.example&wsPath=/ws&allowInsecure=0"
        ))
        .unwrap();
        assert_eq!(node.host, "test.example");
        assert_eq!(node.path, "/ws");
    }

    #[test]
    fn vless_ws_ignores_only_the_redundant_multi_mode() {
        let link = format!("vless://{ID}@example.org:443?security=tls&type=ws&path=%2Fws");
        let plain = parse(&link).unwrap();
        let multi = parse(&format!("{link}&mode=multi")).unwrap();
        assert_eq!(config(&plain, 1080, 8080), config(&multi, 1080, 8080));
        for invalid in [
            format!("{link}&mode=other"),
            format!("{link}&mode=multi&mode=multi"),
            format!("{link}&mode=multi&allowInsecure=1"),
            format!("vless://{ID}@example.org:443?security=tls&type=tcp&mode=multi"),
            format!("vless://{ID}@example.org:443?security=tls&type=grpc&mode=multi"),
            "trojan://example@example.org:443?type=ws&mode=multi".to_owned(),
        ] {
            assert!(parse(&invalid).is_err());
        }
    }

    #[test]
    fn rejects_unsafe_or_unsupported_options_without_echoing_credentials() {
        for query in [
            "type=tcp&security=none",
            "type=ws",
            "type=ws&security=reality",
            "type=ws&security=tls&allowInsecure=1",
            "type=ws&security=tls&skip-cert-verify=true",
            "type=ws&security=tls&flow=xtls-rprx-vision",
            "type=ws&security=tls&encryption=other",
            "type=ws&security=tls&host=ok%0D%0AHeader",
            "type=ws&security=tls&path=%GG",
            "type=ws&security=tls&sni=one&serverName=two",
            "type=ws&security=tls&pcs=pin",
        ] {
            let link = format!("vless://{ID}@example.org:443?{query}");
            let error = parse(&link).err().expect("invalid link accepted");
            assert!(!format!("{error:#}").contains(ID));
        }
    }

    #[test]
    fn rejects_bad_authority() {
        for authority in [
            "bad-id@example.org:443",
            &format!("{ID}@localhost:0"),
            &format!("{ID}@localhost"),
            &format!("{ID}:pass@example.org:443"),
        ] {
            assert!(parse(&format!("vless://{authority}?type=ws&security=tls")).is_err());
        }
    }
}
