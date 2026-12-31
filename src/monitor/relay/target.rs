//! Observe only the proxy request's destination. The observer runs after each
//! successful write and never controls what is forwarded or waits for input.
use std::net::{Ipv4Addr, Ipv6Addr};

#[derive(Default)]
pub(super) enum Probe {
    #[default]
    Off,
    Http(Vec<u8>),
    Socks(Vec<u8>),
}

impl Probe {
    pub(super) fn inspect(&mut self, bytes: &[u8]) -> Option<String> {
        let (prefix, limit, parse): (_, _, fn(&[u8]) -> Option<String>) = match self {
            Self::Off => return None,
            Self::Http(prefix) => (prefix, 8192, http),
            Self::Socks(prefix) => (prefix, 260, connect),
        };
        // Usually one write contains the whole target. Keep a bounded prefix
        // only for fragmented headers and release it as soon as we're done.
        let bytes = &bytes[..bytes.len().min(limit - prefix.len())];
        let input = if prefix.is_empty() {
            bytes
        } else {
            prefix.extend_from_slice(bytes);
            prefix.as_slice()
        };
        let site = parse(input);
        if site.is_some() || input.len() == limit {
            *self = Self::Off;
        } else if prefix.is_empty() {
            prefix.extend_from_slice(bytes);
        }
        site
    }
}

fn host(name: &str) -> String {
    match url::Host::parse(name.trim_end_matches('.')) {
        Ok(url::Host::Ipv4(ip)) => ip.to_string(),
        Ok(url::Host::Ipv6(ip)) => ip.to_string(),
        Ok(url::Host::Domain(s))
            if s.len() <= 253
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)) =>
        {
            s
        }
        _ => String::new(),
    }
}

fn authority(value: &str) -> String {
    let server = value.rsplit('@').next().unwrap_or_default();
    let name = match server.rsplit_once(':') {
        Some((name, port)) if port.parse::<u16>().is_ok() => name,
        _ => server,
    };
    host(name)
}

// None means more bytes are needed. The empty string is an unknown target.
pub(crate) fn http(bytes: &[u8]) -> Option<String> {
    let mut lines = bytes.split_inclusive(|&byte| byte == b'\n');
    let line = lines.next()?.strip_suffix(b"\n")?;
    let Ok(line) = std::str::from_utf8(line) else {
        return Some(String::new());
    };
    let mut parts = line.split_ascii_whitespace();
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next())
    else {
        return Some(String::new());
    };
    if !version.starts_with("HTTP/") {
        return Some(String::new());
    }
    if method.eq_ignore_ascii_case("CONNECT") {
        return Some(authority(target));
    }
    if let Some((scheme, rest)) = target.split_once("://")
        && (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
    {
        return Some(authority(
            rest.split(['/', '?', '#']).next().unwrap_or_default(),
        ));
    }
    for line in lines {
        let line = line.strip_suffix(b"\n")?;
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() {
            return Some(String::new());
        }
        if let Some(value) = line.get(5..)
            && line[..5].eq_ignore_ascii_case(b"host:")
        {
            return Some(authority(
                std::str::from_utf8(value).unwrap_or_default().trim(),
            ));
        }
    }
    None
}

fn connect(bytes: &[u8]) -> Option<String> {
    // VER and CMD have already been forwarded by socks::negotiate.
    match bytes.split_first()? {
        (0, address) => socks_address(address),
        _ => Some(String::new()),
    }
}

pub(super) fn datagram(bytes: &[u8]) -> Option<String> {
    socks_address(bytes.strip_prefix(&[0, 0, 0])?)
}

fn socks_address(bytes: &[u8]) -> Option<String> {
    let (kind, data) = bytes.split_first()?;
    match kind {
        1 => {
            let address: [u8; 4] = data.get(..4)?.try_into().ok()?;
            Some(Ipv4Addr::from(address).to_string())
        }
        3 => {
            let (&len, data) = data.split_first()?;
            let name = data.get(..len as usize)?;
            Some(host(std::str::from_utf8(name).unwrap_or_default()))
        }
        4 => {
            let address: [u8; 16] = data.get(..16)?.try_into().ok()?;
            Some(Ipv6Addr::from(address).to_string())
        }
        _ => Some(String::new()),
    }
}
