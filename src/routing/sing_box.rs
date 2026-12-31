//! Translate the same validated policy into sing-box 1.14 native rules.
use super::{Core, LAN_CIDRS, Mode, Parsed, Rules};
use anyhow::{Context, Result};
use serde_json::{Value, json};

// A DNS "route" action selects a single server. Try the preceding resolvers
// in order, returning the first successful response. The final matched route
// is terminal even on failure, so internal names never fall back to public DNS.
fn dns_group(
    servers: &mut Vec<Value>,
    rules: &mut Vec<Value>,
    addresses: &[String],
    prefix: &str,
    domains: &[String],
) {
    for (index, address) in addresses.iter().enumerate() {
        let tag = format!("{prefix}-{index}");
        servers.push(json!({"type":"udp","tag":tag,"server":address}));
        let mut rule = json!({"action":"route","server":tag});
        if !domains.is_empty() {
            rule["domain_suffix"] = json!(domains);
        }
        if index + 1 < addresses.len() {
            rule["action"] = json!("evaluate");
            rule["tag"] = json!(tag);
            rules.push(rule);
            rules.push(json!({"match_response":tag,"response_rcode":"NOERROR","action":"respond"}));
        } else {
            rules.push(rule);
        }
    }
}

fn dns(parsed: &Parsed, split: bool) -> Value {
    let mut servers = Vec::new();
    let mut rules = Vec::new();
    if split {
        dns_group(
            &mut servers,
            &mut rules,
            &parsed.internal,
            "internal",
            &parsed.direct.0,
        );
    }
    if parsed.dns.is_empty() {
        servers.push(json!({"type":"local","tag":"default-0"}));
    } else {
        dns_group(&mut servers, &mut rules, &parsed.dns, "default", &[]);
    }
    json!({"servers":servers,"rules":rules,"final":"default-0"})
}

fn route(mut rule: Value, tag: &str) -> Value {
    if tag == "blocked" {
        rule["action"] = json!("reject");
    } else {
        rule["action"] = json!("route");
        rule["outbound"] = json!(tag);
    }
    rule
}

pub(super) fn apply(settings: &Rules, parsed: Parsed, config: &mut Value) -> Result<()> {
    let split = matches!(settings.mode, Mode::Rules | Mode::China);
    config["dns"] = dns(&parsed, split);
    // Bootstrap the remote node independently of destination DNS rules.
    config["route"] = json!({"rules":[],"final":"proxy","default_domain_resolver":"default-0"});
    if !split {
        return Ok(());
    }
    config["outbounds"]
        .as_array_mut()
        .context("缺少代理出站")?
        .push(json!({"type":"direct","tag":"direct"}));

    let mut rules = Vec::new();
    let mut ip_rules = Vec::new();
    let multi_dns = parsed.dns.len() > 1;
    for (tag, (domains, ips)) in [
        ("blocked", parsed.blocked),
        ("direct", parsed.direct),
        ("proxy", parsed.proxy),
    ] {
        if !domains.is_empty() {
            // Resolving before the direct dial lets the DNS rules above run
            // instead of using the node's single bootstrap resolver.
            if tag == "direct" && (!parsed.internal.is_empty() || multi_dns) {
                rules.push(json!({"domain_suffix":domains,"action":"resolve"}));
            }
            rules.push(route(json!({"domain_suffix":domains}), tag));
        }
        if !ips.is_empty() {
            let rule = route(json!({"ip_cidr":ips}), tag);
            rules.push(rule.clone());
            ip_rules.push(rule);
        }
    }
    if settings.lan {
        if multi_dns {
            rules.push(json!({"domain_suffix":["localhost","local"],"action":"resolve"}));
        }
        rules.push(route(
            json!({"domain_suffix":["localhost","local"]}),
            "direct",
        ));
        let rule = route(json!({"ip_cidr":LAN_CIDRS}), "direct");
        rules.push(rule.clone());
        ip_rules.push(rule);
    }
    if settings.needs_geo() {
        let [ip, site] = Core::SingBox.geo_files();
        config["route"]["rule_set"] = json!([
            {"type":"local","tag":"geoip-cn","format":"source","path":ip},
            {"type":"local","tag":"geosite-cn","format":"source","path":site}
        ]);
        if multi_dns {
            rules.push(json!({"rule_set":"geosite-cn","action":"resolve"}));
        }
        rules.push(route(json!({"rule_set":"geosite-cn"}), "direct"));
        let rule = route(json!({"rule_set":"geoip-cn"}), "direct");
        rules.push(rule.clone());
        ip_rules.push(rule);
    }
    // Mirror IPIfNonMatch. First match domain names and already-known IPs
    // (including TUN destinations), then resolve only unmatched hostnames.
    if !ip_rules.is_empty() {
        rules.push(json!({"action":"resolve"}));
        rules.extend(ip_rules);
    }
    config["route"]["rules"] = Value::Array(rules);
    Ok(())
}

pub fn append_sing_box_tun(
    config: &mut Value,
    name: &str,
    addresses: &[&str],
    routes: Vec<String>,
) -> Result<()> {
    config["inbounds"]
        .as_array_mut()
        .context("缺少入站配置")?
        .push(json!({
            "type":"tun", "tag":"tun", "interface_name":name, "mtu":1400,
            "address":addresses,
            "auto_route":true, "route_address":routes, "dns_mode":"disabled"
        }));
    // Bind egress to the physical interface, including DNS and direct dials.
    config["route"]["auto_detect_interface"] = json!(true);
    config["route"]["rules"]
        .as_array_mut()
        .context("缺少分流规则")?
        .insert(
            0,
            json!({"inbound":"tun","action":"sniff","sniffer":["http","tls","quic"]}),
        );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Ports;

    const PORTS: Ports = Ports {
        socks: 1080,
        http: 8080,
    };
    const TUIC: &str = "tuic://00112233-4455-4677-8899-aabbccddeeff:test@edge.example:443";

    fn policy(mode: Mode) -> Rules {
        Rules {
            mode,
            blocked: "ads.example,192.0.2.8".into(),
            direct: "*.NAS.example,10.23.1.2/16".into(),
            proxy: "::1".into(),
            dns: "192.0.2.53,2001:db8::53".into(),
            internal_dns: "10.0.0.53,10.0.1.53".into(),
            ..Default::default()
        }
    }

    #[test]
    fn global_modes_ignore_split_rules_and_direct_stays_on_xray() {
        let proxy = policy(Mode::Proxy).config(PORTS, TUIC).unwrap();
        assert_eq!(Core::from_config(&proxy), Core::SingBox);
        assert_eq!(proxy["route"]["final"], "proxy");
        assert_eq!(proxy["route"]["rules"], json!([]));
        assert_eq!(proxy["dns"]["servers"].as_array().unwrap().len(), 2);
        assert!(proxy.get("routing").is_none());
        let direct = policy(Mode::Direct).config(PORTS, TUIC).unwrap();
        assert_eq!(Core::from_config(&direct), Core::Xray);
        assert_eq!(direct["outbounds"][0]["protocol"], "freedom");
    }

    #[test]
    fn split_preserves_priority_dns_groups_and_local_rule_sets() {
        let config = policy(Mode::China).config(PORTS, TUIC).unwrap();
        assert_eq!(config["outbounds"][0]["type"], "tuic");
        assert_eq!(config["outbounds"][1]["type"], "direct");
        let rules = config["route"]["rules"].as_array().unwrap();
        assert_eq!(rules[0]["action"], "reject");
        assert_eq!(rules[1]["ip_cidr"][0], "192.0.2.8");
        assert_eq!(rules[2]["action"], "resolve");
        assert_eq!(rules[3]["domain_suffix"][0], "nas.example");
        assert_eq!(rules[3]["outbound"], "direct");
        assert_eq!(rules[4]["ip_cidr"][0], "10.23.0.0/16");
        assert_eq!(rules[5]["outbound"], "proxy");
        assert_eq!(rules.last().unwrap()["rule_set"], "geoip-cn");
        for (i, file) in Core::SingBox.geo_files().iter().enumerate() {
            let set = &config["route"]["rule_set"][i];
            assert_eq!(set["type"], "local");
            assert_eq!(set["path"], *file);
        }
        let dns = &config["dns"]["rules"];
        assert_eq!(dns[0]["action"], "evaluate");
        assert_eq!(dns[0]["domain_suffix"], json!(["nas.example"]));
        assert_eq!(dns[1]["match_response"], "internal-0");
        assert_eq!(dns[2]["action"], "route");
        assert_eq!(dns[2]["server"], "internal-1");
        assert_eq!(dns[2]["domain_suffix"], dns[0]["domain_suffix"]);
        assert_eq!(dns[3]["server"], "default-0");
    }

    #[test]
    fn tun_preserves_route_scope_and_does_not_hijack_dns() {
        let mut config = Rules::default().config(PORTS, TUIC).unwrap();
        append_sing_box_tun(
            &mut config,
            "raykoi7",
            &["fd73:6c69:6e6b::1/126"],
            vec!["2000::/3".into()],
        )
        .unwrap();
        let tun = &config["inbounds"][2];
        assert_eq!(tun["interface_name"], "raykoi7");
        assert_eq!(tun["route_address"], json!(["2000::/3"]));
        assert_eq!(tun["dns_mode"], "disabled");
        assert_eq!(config["route"]["auto_detect_interface"], true);
        assert_eq!(config["route"]["rules"][0]["inbound"], "tun");
        assert_eq!(config["dns"]["servers"][0]["type"], "local");
    }

    #[test]
    #[ignore = "requires RAYKOI_TEST_SING_BOX, config check only"]
    fn sing_box_checks_split_and_tun() -> Result<()> {
        use std::{
            fs,
            io::Write,
            process::{Command, Stdio},
        };
        let binary = fs::canonicalize(std::env::var_os("RAYKOI_TEST_SING_BOX").unwrap())?;
        let dir = tempfile::tempdir()?;
        let [ip, site] = Core::SingBox.geo_files();
        fs::write(
            dir.path().join(ip),
            r#"{"version":3,"rules":[{"ip_cidr":["192.0.2.0/24"]}]}"#,
        )?;
        fs::write(
            dir.path().join(site),
            r#"{"version":3,"rules":[{"domain_suffix":["example"]}]}"#,
        )?;
        for (mode, ipv6) in [
            (Mode::Proxy, true),
            (Mode::Rules, true),
            (Mode::China, false),
            (Mode::China, true),
        ] {
            let mut config = policy(mode).config(PORTS, TUIC)?;
            if mode == Mode::China {
                let mut addresses = vec!["198.18.0.1/30"];
                let mut routes = vec!["8.0.0.0/8".into()];
                if ipv6 {
                    addresses.push("fd73:6c69:6e6b::1/126");
                    routes.push("2000::/3".into());
                }
                append_sing_box_tun(&mut config, "raykoi7", &addresses, routes)?;
            }
            let mut child = Command::new(&binary)
                .current_dir(dir.path())
                .args(["check", "-c", "stdin"])
                .stdin(Stdio::piped())
                .spawn()?;
            child
                .stdin
                .take()
                .unwrap()
                .write_all(&serde_json::to_vec(&config)?)?;
            assert!(child.wait()?.success());
        }
        Ok(())
    }
}
