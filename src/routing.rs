//! Only typed rules cross the privilege boundary. Never accept paths or raw fragments.
mod sing_box;

use crate::{
    Ports,
    engine::{Core, Engine},
    node,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
pub use sing_box::append_sing_box_tun;
use std::net::IpAddr;

impl Core {
    pub fn geo_files(self) -> [&'static str; 2] {
        match self {
            Self::Xray => ["geoip.dat", "geosite.dat"],
            Self::SingBox => ["geoip-cn.json", "geosite-cn.json"],
        }
    }
}

const LAN_CIDRS: [&str; 9] = [
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "::1/128",
    "fc00::/7",
    "fe80::/10",
];

#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Proxy,
    Direct,
    Rules,
    China,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub mode: Mode,
    pub direct: String,
    pub proxy: String,
    pub blocked: String,
    pub lan: bool,
    pub dns: String,
    pub internal_dns: String,
}
impl Default for Rules {
    fn default() -> Self {
        Self {
            mode: Mode::Proxy,
            direct: String::new(),
            proxy: String::new(),
            blocked: String::new(),
            lan: true,
            dns: String::new(),
            internal_dns: String::new(),
        }
    }
}

fn parts(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | ';' | '；'))
        .filter(|s| !s.is_empty())
}
type Targets = (Vec<String>, Vec<String>);

struct Parsed {
    direct: Targets,
    proxy: Targets,
    blocked: Targets,
    dns: Vec<String>,
    internal: Vec<String>,
}

fn targets(s: &str) -> Result<Targets> {
    ensure!(s.len() <= 8192, "规则过长");
    let (mut domains, mut ips) = (vec![], vec![]);
    for part in parts(s) {
        if let Ok(addr) = part.parse::<IpAddr>() {
            ips.push(addr.to_string());
        } else if let Ok(net) = part.parse::<ipnet::IpNet>() {
            ips.push(net.trunc().to_string());
        } else {
            let name = part
                .strip_prefix("*.")
                .unwrap_or(part)
                .trim_end_matches('.');
            ensure!(
                !name.is_empty()
                    && name.len() <= 253
                    && !name.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                    && name.split('.').all(|label| !label.is_empty()
                        && label.len() <= 63
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')),
                "请输入有效域名、IP 或 CIDR，多个值用逗号分隔"
            );
            domains.push(name.to_ascii_lowercase());
        }
        ensure!(domains.len() + ips.len() <= 512, "每组最多 512 条规则");
    }
    Ok((domains, ips))
}
fn resolvers(s: &str) -> Result<Vec<String>> {
    ensure!(s.len() <= 512, "DNS 列表过长");
    let hosts = parts(s)
        .map(|p| {
            p.parse::<IpAddr>()
                .map(|ip| ip.to_string())
                .context("DNS 服务器必须是 IPv4 或 IPv6 地址")
        })
        .collect::<Result<Vec<_>>>()?;
    ensure!(hosts.len() <= 4, "每组最多 4 个 DNS 服务器");
    Ok(hosts)
}
impl Rules {
    pub fn needs_geo(&self) -> bool {
        self.mode == Mode::China
    }
    fn parse(&self) -> Result<Parsed> {
        let direct = targets(&self.direct)?;
        let proxy = targets(&self.proxy)?;
        let blocked = targets(&self.blocked)?;
        let dns = resolvers(&self.dns)?;
        let internal = resolvers(&self.internal_dns)?;
        ensure!(
            internal.is_empty() || !direct.0.is_empty(),
            "使用直连 DNS 前，请在直连规则中添加至少一个域名"
        );
        Ok(Parsed {
            direct,
            proxy,
            blocked,
            dns,
            internal,
        })
    }
    pub fn apply(&self, config: &mut Value) -> Result<()> {
        let parsed = self.parse()?;
        if matches!(Core::from_config(config), Core::SingBox) {
            return sing_box::apply(self, parsed, config);
        }
        let Parsed {
            mut direct,
            mut proxy,
            mut blocked,
            dns,
            internal,
        } = parsed;
        for domains in [&mut direct.0, &mut proxy.0, &mut blocked.0] {
            for domain in domains {
                domain.insert_str(0, "domain:");
            }
        }
        let split = matches!(self.mode, Mode::Rules | Mode::China);
        let mut rules = Vec::new();
        let mut freedom = json!({"tag":"direct","protocol":"freedom","settings":{}});
        if !dns.is_empty() || (split && !internal.is_empty()) {
            let mut servers: Vec<Value> = dns.into_iter().map(Value::String).collect();
            if servers.is_empty() {
                servers.push(json!("localhost"));
            }
            if split {
                for address in internal {
                    servers
                        .push(json!({"address":address, "domains":direct.0,"skipFallback":true}));
                }
            }
            config["dns"] =
                json!({"servers":servers,"disableFallbackIfMatch":true,"tag":"raykoi-dns"});
            freedom["settings"]["domainStrategy"] = json!("UseIP");
            rules.push(json!({"type":"field","inboundTag":["raykoi-dns"],"outboundTag":"direct"}));
        }
        if self.mode == Mode::Direct {
            config["outbounds"] = json!([freedom]);
        } else {
            let out = config["outbounds"].as_array_mut().context("缺少代理出站")?;
            out.push(freedom);
            if split && (!blocked.0.is_empty() || !blocked.1.is_empty()) {
                out.push(json!({"tag":"blocked","protocol":"freedom","settings":{"firewall":[{"action":"block"}]}}));
            }
        }
        if split {
            for (tag, (domains, ips)) in
                [("blocked", blocked), ("direct", direct), ("proxy", proxy)]
            {
                if !domains.is_empty() {
                    rules.push(json!({"type":"field","domain":domains,"outboundTag":tag}));
                }
                if !ips.is_empty() {
                    rules.push(json!({"type":"field","ip":ips,"outboundTag":tag}));
                }
            }
            if self.lan {
                rules.push(json!({"type":"field","domain":["domain:localhost","domain:local"],"outboundTag":"direct"}));
                rules.push(json!({"type":"field","ip":LAN_CIDRS,"outboundTag":"direct"}));
            }
            if self.needs_geo() {
                rules.push(json!({"type":"field","domain":["geosite:cn"],"outboundTag":"direct"}));
                rules.push(json!({"type":"field","ip":["geoip:cn"],"outboundTag":"direct"}));
            }
        }
        config["routing"] =
            json!({"domainStrategy":if split {"IPIfNonMatch"}else{"AsIs"},"rules":rules});
        Ok(())
    }
    pub fn verify(&self) -> Result<()> {
        self.parse().map(|_| ())
    }
    pub fn start(
        &self,
        reservations: [std::net::TcpListener; 2],
        link: &str,
        routes: crate::monitor::routes::Routes,
    ) -> Result<Engine> {
        let ports = Ports {
            socks: reservations[0].local_addr()?.port(),
            http: reservations[1].local_addr()?.port(),
        };
        let mut config = self.config(ports, link)?;
        let core = Core::from_config(&config);
        let binary = core.resolve()?;
        if self.needs_geo() {
            for file in core.geo_files() {
                ensure!(binary.with_file_name(file).is_file(), "缺少分流文件 {file}");
            }
        }
        Engine::start_metered(&binary, &mut config, reservations, routes)
    }
    pub fn config(&self, ports: Ports, link: &str) -> Result<Value> {
        let mut config = if self.mode == Mode::Direct {
            json!({"log":{"loglevel":"error","access":"none"},
            "inbounds":[
                {"tag":"socks-in","listen":"127.0.0.1","port":ports.socks,"protocol":"socks","settings":{"auth":"noauth","udp":true}},
                {"tag":"http-in","listen":"127.0.0.1","port":ports.http,"protocol":"http","settings":{}}
            ]})
        } else {
            node::config(&node::parse(link)?, ports.socks, ports.http)
        };
        self.apply(&mut config)?;
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_dns_and_routes() {
        let policy = Rules {
            mode: Mode::China,
            blocked: "ads.test".into(),
            direct: "nas.test,10.1.2.3/16".into(),
            proxy: "::1".into(),
            dns: "1.1.1.1".into(),
            internal_dns: "10.0.0.53".into(),
            ..Default::default()
        };
        let mut cfg = json!({"outbounds":[{"tag":"proxy"}]});
        policy.apply(&mut cfg).unwrap();
        let r = &cfg["routing"]["rules"];
        assert_eq!(r[1]["outboundTag"], "blocked");
        assert_eq!(r[3]["ip"][0], "10.1.0.0/16");
        assert_eq!(r[4]["outboundTag"], "proxy");
        assert_eq!(cfg["dns"]["servers"][1]["domains"][0], "domain:nas.test");
        assert_eq!(cfg["dns"]["disableFallbackIfMatch"], true);
        for bad in [
            "ext:/tmp/foo:bar",
            "localhost:53",
            "1.2.3.4/33",
            "https://a",
            "999.999.9.9",
        ] {
            assert!(targets(bad).is_err())
        }
        assert!(resolvers("localhost").is_err());
    }
    #[test]
    fn direct_ignores_node_and_unused_rules() {
        let mut cfg = json!({});
        Rules {
            mode: Mode::Direct,
            ..Default::default()
        }
        .apply(&mut cfg)
        .unwrap();
        assert_eq!(cfg["outbounds"][0]["protocol"], "freedom");
        assert_eq!(cfg["routing"]["rules"], json!([]));
    }
}
