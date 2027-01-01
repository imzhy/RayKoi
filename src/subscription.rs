//! Bounded, one-shot downloads. The caller replaces a subscription only on success.
use crate::{
    Ports,
    http_client::{self, Route, loopback},
    node,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose};
use std::{collections::HashSet, net::Ipv4Addr};
use url::Url;

const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_LINKS: usize = 4096;

fn checked_url(input: &str) -> Result<Url> {
    ensure!(
        input.len() <= 8192
            && !input.contains(['\\', '"'])
            && !input.contains(|c: char| c.is_whitespace() || c.is_control())
            && input
                .split_once("://")
                .is_some_and(|(_, rest)| !rest.starts_with('/')),
        "订阅地址格式无效"
    );
    let mut url = Url::parse(input).context("订阅地址格式无效")?;
    ensure!(url.has_host(), "订阅地址缺少主机名");
    ensure!(
        url.scheme() == "https" || (url.scheme() == "http" && loopback(&url)),
        "请使用 HTTPS 订阅地址，HTTP 仅允许本机回环地址"
    );
    ensure!(
        url.username().is_empty() && url.password().is_none() && url.port() != Some(0),
        "订阅地址不能包含用户名、密码或无效端口"
    );
    url.set_fragment(None);
    Ok(url)
}

pub fn validate(url: &str) -> Result<()> {
    checked_url(url).map(|_| ())
}

pub fn fetch(url: &str, node: Option<Ports>) -> Result<Vec<String>> {
    let url = checked_url(url)?;
    let body = if loopback(&url) {
        // Never disclose local subscription tokens to either proxy.
        http_client::run(download(&url, Route::Direct))?
    } else {
        http_client::run(http_client::with_fallback(node, async |route| {
            download(&url, route).await
        }))?
    };
    parse_body(&body)
}

async fn download(url: &Url, route: Route) -> Result<Vec<u8>> {
    let client = route.client(8, 20, |builder| {
        // Some providers select the share-link feed by client compatibility.
        let builder = builder.user_agent(concat!(
            "RayKoi/",
            env!("CARGO_PKG_VERSION"),
            " (compatible; v2rayN)"
        ));
        if loopback(url) {
            let local = (Ipv4Addr::LOCALHOST, 0).into();
            builder
                .resolve("localhost", local)
                .resolve("localhost.", local)
        } else {
            builder.https_only(true)
        }
    })?;
    let mut response = client
        .get(url.clone())
        .send()
        .await
        .map_err(http_client::request_error)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(http_client::network_error(format!(
            "订阅服务返回 HTTP {}，预期 HTTP 200",
            response.status().as_u16()
        )));
    }
    // A compressed or chunked response may have no advertised decoded length.
    ensure!(
        response.content_length().unwrap_or(0) <= MAX_BYTES as u64,
        "订阅响应超过 2 MiB"
    );
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(http_client::request_error)? {
        ensure!(chunk.len() <= MAX_BYTES - body.len(), "订阅响应超过 2 MiB");
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn decode_base64(s: &str) -> Result<Vec<u8>> {
    let compact: Vec<_> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let engine = match (s.contains(['-', '_']), compact.ends_with(b"=")) {
        (false, true) => general_purpose::STANDARD,
        (false, false) => general_purpose::STANDARD_NO_PAD,
        (true, true) => general_purpose::URL_SAFE,
        (true, false) => general_purpose::URL_SAFE_NO_PAD,
    };
    engine
        .decode(compact)
        .context("订阅内容不是有效的分享链接列表或 Base64")
}

pub fn parse_body(body: &[u8]) -> Result<Vec<String>> {
    ensure!(body.len() <= MAX_BYTES, "订阅响应超过 2 MiB");
    let text = std::str::from_utf8(body)
        .context("订阅内容编码无效")?
        .trim_start_matches('\u{feff}');
    let decoded;
    let text = if text.contains("://") {
        text
    } else {
        decoded = decode_base64(text)?;
        std::str::from_utf8(&decoded).context("订阅内容编码无效")?
    };
    let mut seen = HashSet::new();
    let mut links = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if node::parse(line).is_err() {
            continue;
        }
        // Two remarks for the same link should retain the first display name.
        let endpoint = line.split_once('#').map_or(line, |(endpoint, _)| endpoint);
        if seen.insert(endpoint) {
            ensure!(links.len() < MAX_LINKS, "单个订阅最多支持 4096 个节点");
            links.push(line.to_owned());
        }
    }
    ensure!(!links.is_empty(), "订阅中没有可用的节点");
    Ok(links)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    const LINK: &str =
        "vless://00112233-4455-4677-8899-aabbccddeeff@test.invalid:443?type=ws&security=tls";

    #[test]
    fn validate_without_leaking_subscription_credentials() {
        for invalid in [
            "file:///secret",
            "http://localhost.invalid/secret",
            "http://127.0.0.1@remote.invalid/secret",
            "https://user:secret@remote.invalid/",
            "https://example.invalid:0/secret",
            "https://example.invalid/secret\"\ninsecure",
            "https://example.invalid/secret\\",
        ] {
            let error = validate(invalid).unwrap_err();
            assert!(!format!("{error:#}").contains("secret"));
        }
        validate("https://example.invalid/feed?token=a%2Bb#remark").unwrap();
        validate("http://[::1]:8080/").unwrap();
        validate("http://localhost/").unwrap();
    }

    #[test]
    fn mixed_plain_and_wrapped_base64_preserve_order() {
        let second = format!("{LINK}&path=%2Ftwo#北京");
        let first = format!("{LINK}#节点🚀");
        let text = format!("\u{feff}  {first} \r\nvmess://unsupported\n{LINK}#alias\n{second}");
        let expected = vec![first, second];
        assert_eq!(parse_body(text.as_bytes()).unwrap(), expected);
        for engine in [
            general_purpose::STANDARD,
            general_purpose::URL_SAFE,
            general_purpose::STANDARD_NO_PAD,
            general_purpose::URL_SAFE_NO_PAD,
        ] {
            let encoded = engine.encode(&text);
            let wrapped = format!("{}\r\n{}", &encoded[..40], &encoded[40..]);
            assert_eq!(parse_body(wrapped.as_bytes()).unwrap(), expected);
        }
    }

    #[test]
    fn unusable_subscription_is_an_error() {
        for invalid in ["", " ", "%%%%", "ss://unsupported", "vless://bad"] {
            assert!(parse_body(invalid.as_bytes()).is_err());
        }
        assert!(parse_body(&vec![b'a'; MAX_BYTES + 1]).is_err());
    }

    fn loopback_response(response: Vec<u8>) -> Result<Vec<String>> {
        use std::{net::TcpListener, thread, time::Duration};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let limit = Some(Duration::from_secs(5));
            socket.set_read_timeout(limit).unwrap();
            socket.set_write_timeout(limit).unwrap();
            let mut request = [0u8; 2048];
            let mut used = 0;
            while !request[..used].windows(4).any(|w| w == b"\r\n\r\n") {
                let n = socket.read(&mut request[used..]).unwrap();
                assert_ne!(n, 0);
                used += n;
            }
            assert!(request.starts_with(b"GET /list?token=private "));
            let headers = std::str::from_utf8(&request[..used]).unwrap();
            assert!(headers.lines().any(|line| {
                line.split_once(':').is_some_and(|(key, value)| {
                    key.eq_ignore_ascii_case("user-agent")
                        && value.trim().starts_with("RayKoi/")
                        && value.contains("compatible; v2rayN")
                })
            }));
            socket.write_all(&response).unwrap();
        });
        let result = fetch(
            &format!("http://localhost:{port}/list?token=private#local"),
            Some(Ports {
                http: port,
                socks: 10808,
            }),
        );
        server.join().unwrap();
        if let Err(error) = &result {
            assert!(!format!("{error:#}").contains("private"));
        }
        result
    }

    #[test]
    fn compatible_feed_imports_both_cores_and_skips_unknown_protocols() {
        let link = format!(
            "{LINK}&encryption=none&mode=multi&host=edge.example&sni=site.example&path=%2Fws&fp=edge"
        );
        let tuic = "tuic://00112233-4455-4677-8899-aabbccddeeff:demo@edge.example:443?alpn=h3";
        let hy2 = "hy2://demo@server.example:443";
        let body = general_purpose::STANDARD.encode(format!(
            "unknown://unsupported\n{link}\n{tuic}\n{hy2}\n{tuic}#duplicate\n"
        ));
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        assert_eq!(
            loopback_response(response.into_bytes()).unwrap(),
            [link.as_str(), tuic, hy2]
        );
    }

    #[test]
    fn loopback_fetch_checks_http_status_and_ignores_redirects() {
        for status in [
            "200 OK",
            "206 Partial Content",
            "302 Found",
            "403 Forbidden",
            "500 Internal Server Error",
        ] {
            let response = format!(
                "HTTP/1.1 {status}\r\nLocation: /other\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{LINK}",
                LINK.len()
            );
            let result = loopback_response(response.into_bytes());
            if status == "200 OK" {
                assert_eq!(result.unwrap(), [LINK]);
            } else {
                let error = result.unwrap_err().to_string();
                assert!(error.contains(&format!("HTTP {}", &status[..3])));
                assert!(error.contains("HTTP 200"));
            }
        }
    }

    #[test]
    fn gzip_is_decoded_and_truncated_bodies_are_rejected() {
        // The same LINK as above compressed with gzip.
        let compressed = general_purpose::STANDARD
            .decode("H4sIAAAAAAAACgXBWwqAIBAAwNv0Z6aulYHUVXxsIEhEuxnevplWkWiTcpqU0toYAWCtgHlZxLo6J0KIMaWcEc/zYCQey9VCLXkDMDv3G/1HA2F6n8Ldc6UffmUc4lIAAAA=")
            .unwrap();
        let mut response = format!(
            "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n",
            compressed.len()
        )
        .into_bytes();
        response.extend(compressed);
        assert_eq!(loopback_response(response).unwrap(), [LINK]);
        let short = format!("HTTP/1.1 200 OK\r\nContent-Length: 999\r\n\r\n{LINK}");
        assert!(loopback_response(short.into_bytes()).is_err());
    }

    #[test]
    fn chunked_body_cannot_exceed_two_mib() {
        let n = MAX_BYTES + 1;
        let mut response =
            format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{n:x}\r\n").into_bytes();
        response.extend_from_slice(LINK.as_bytes());
        response.resize(response.len() + n - LINK.len(), b' ');
        response.extend_from_slice(b"\r\n0\r\n\r\n");
        let error = loopback_response(response).unwrap_err();
        assert!(error.to_string().contains("2 MiB"));
    }
}
