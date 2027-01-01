//! One-shot requests on the existing background workers.
use crate::{Ports, system_proxy};
use anyhow::{Context, Result};
use reqwest::{Client, ClientBuilder, NoProxy, Proxy};
use std::{env, fmt, time::Duration};
use url::{Host, Url};

pub fn run<T>(request: impl Future<Output = Result<T>>) -> Result<T> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("无法启动网络请求")?;
    let result = runtime.block_on(request);
    // Do not wait past the request deadline for a blocked system DNS resolver.
    runtime.shutdown_background();
    result
}

pub fn client(
    connect_secs: u64,
    total_secs: u64,
    configure: impl Fn(ClientBuilder) -> ClientBuilder,
) -> Result<Client> {
    let build = |native_roots| {
        let builder = Client::builder()
            .use_rustls_tls()
            .tls_built_in_native_certs(native_roots)
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(connect_secs))
            .timeout(Duration::from_secs(total_secs));
        configure(builder).build()
    };
    // Invalid system certificate stores can prevent client construction. Both
    // attempts include WebPKI roots and verify hostnames and certificate chains.
    build(true).or_else(|_| build(false)).map_err(request_error)
}

pub enum Route {
    Node(u16),
    System(Box<Proxy>),
    Direct,
}

pub fn loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
        // Non-special URL schemes such as socks5h can keep an IPv4 host as a domain.
        Some(Host::Domain(name)) => {
            name.strip_suffix('.')
                .unwrap_or(name)
                .eq_ignore_ascii_case("localhost")
                || name
                    .parse::<std::net::Ipv4Addr>()
                    .is_ok_and(|ip| ip.is_loopback())
        }
        None => false,
    }
}

impl Route {
    pub fn client(
        self,
        connect_secs: u64,
        total_secs: u64,
        configure: impl Fn(ClientBuilder) -> ClientBuilder,
    ) -> Result<Client> {
        let proxy = match self {
            Self::Node(port) => {
                Some(Proxy::all(format!("http://127.0.0.1:{port}")).map_err(request_error)?)
            }
            Self::System(proxy) => Some(*proxy),
            Self::Direct => None,
        };
        client(connect_secs, total_secs, |builder| {
            // Prevent implicit environment proxies, especially on the final attempt.
            let builder = builder.no_proxy();
            configure(match &proxy {
                Some(proxy) => builder.proxy(proxy.clone()),
                None => builder,
            })
        })
    }
}

fn proxy_url(raw: &str, node: Option<Ports>) -> Option<Url> {
    let raw = raw.trim();
    let url = if raw.contains("://") {
        Url::parse(raw)
    } else {
        Url::parse(&format!("http://{raw}"))
    }
    .ok()?;
    if !url.has_host()
        || !matches!(
            url.scheme(),
            "http" | "https" | "socks4" | "socks4a" | "socks5" | "socks5h"
        )
        || url.port() == Some(0)
        || !matches!(url.path(), "" | "/")
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    // RayKoi itself may already own the system proxy.
    if loopback(&url)
        && let Some(ports) = node
        && let Some(port) = url.port_or_known_default()
        && (port == ports.http || port == ports.socks)
    {
        return None;
    }
    Some(url)
}

fn system_route(node: Option<Ports>) -> Option<Route> {
    system_proxy::https_proxy()
        .into_iter()
        .chain(
            ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
                .into_iter()
                .filter_map(|key| env::var(key).ok()),
        )
        .find_map(|raw| Proxy::all(proxy_url(&raw, node)?).ok())
        .map(|proxy| Route::System(Box::new(proxy.no_proxy(NoProxy::from_env()))))
}

/// Only retry transport and HTTP failures. A bad checksum, malformed feed
/// or local filesystem error must not cause another request.
pub async fn with_fallback<T>(
    node: Option<Ports>,
    attempt: impl AsyncFnMut(Route) -> Result<T>,
) -> Result<T> {
    try_routes(node, || system_route(node), attempt).await
}

pub(crate) async fn try_routes<T>(
    node: Option<Ports>,
    system: impl FnOnce() -> Option<Route>,
    mut attempt: impl AsyncFnMut(Route) -> Result<T>,
) -> Result<T> {
    let proxies = node
        .map(|ports| Route::Node(ports.http))
        .into_iter()
        .chain(std::iter::once_with(system).flatten());
    for route in proxies {
        match attempt(route).await {
            Err(error) if error.is::<NetworkFailure>() => continue,
            result => return result,
        }
    }
    attempt(Route::Direct).await
}

#[derive(Debug)]
struct NetworkFailure(String);

impl fmt::Display for NetworkFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NetworkFailure {}

pub fn network_error(message: impl Into<String>) -> anyhow::Error {
    NetworkFailure(message.into()).into()
}

// Never attach a reqwest error to an anyhow chain. It can include a private
// subscription URL, a query token or a proxy address with credentials.
pub fn request_error(error: reqwest::Error) -> anyhow::Error {
    if error.is_timeout() {
        network_error("网络请求超时")
    } else if error.is_connect() {
        network_error("网络连接或 TLS 证书验证失败")
    } else {
        network_error("网络请求失败，请检查地址和网络")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    const NODE: Ports = Ports {
        http: 10809,
        socks: 10808,
    };

    #[test]
    fn skips_our_own_listeners_and_invalid_proxies() {
        for raw in [
            "127.0.0.1:10809",
            "http://localhost:10809",
            "socks5h://127.0.0.1:10808",
            "http://[::1]:10809",
            "file:///tmp/socket",
            "http://proxy:0",
            "http://proxy/path",
        ] {
            assert!(proxy_url(raw, Some(NODE)).is_none(), "{raw}");
        }
        assert!(proxy_url("127.0.0.1:10809", None).is_some());
        assert!(proxy_url("https://other.example:10809", Some(NODE)).is_some());
    }

    #[test]
    fn successful_node_and_non_network_errors_stop_immediately() -> Result<()> {
        run(async {
            for success in [true, false] {
                let result = try_routes(
                    Some(NODE),
                    || panic!("system proxy queried"),
                    async |route| {
                        assert!(matches!(route, Route::Node(10809)));
                        anyhow::ensure!(success, "checksum mismatch");
                        Ok(())
                    },
                )
                .await;
                assert_eq!(result.is_ok(), success);
            }
            try_routes(
                None,
                || None,
                async |route| {
                    assert!(matches!(route, Route::Direct));
                    Ok(())
                },
            )
            .await
        })
    }

    // All three listeners are local. A proxy receives an absolute URI, whereas
    // a direct connection to the origin must send only the path.
    fn serve(proxy: bool, status: u16) -> Result<(u16, thread::JoinHandle<()>)> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = String::new();
            BufReader::new(&socket).read_line(&mut request).unwrap();
            let prefix = if proxy {
                "GET http://127.0.0.1:"
            } else {
                "GET /feed "
            };
            assert!(request.starts_with(prefix));
            write!(
                socket,
                "HTTP/1.1 {status} Test\r\nContent-Length: 0\r\n\r\n"
            )
            .unwrap();
        });
        Ok((port, server))
    }

    #[test]
    fn node_then_system_then_unproxied_origin() -> Result<()> {
        let (node, first) = serve(true, 502)?;
        let (system, second) = serve(true, 503)?;
        let (origin, last) = serve(false, 200)?;
        let proxy = Proxy::all(format!("http://127.0.0.1:{system}"))?;
        let mut statuses = Vec::new();
        run(try_routes(
            Some(Ports { http: node, ..NODE }),
            || Some(Route::System(Box::new(proxy))),
            async |route| {
                let response = route
                    .client(2, 4, |b| b)?
                    .get(format!("http://127.0.0.1:{origin}/feed"))
                    .send()
                    .await
                    .map_err(request_error)?;
                statuses.push(response.status().as_u16());
                if response.status().is_success() {
                    Ok(())
                } else {
                    Err(network_error("HTTP failure"))
                }
            },
        ))?;
        assert_eq!(statuses, [502, 503, 200]);
        for server in [first, second, last] {
            server.join().unwrap();
        }
        Ok(())
    }

    #[test]
    fn system_success_skips_direct_and_errors_hide_credentials() -> Result<()> {
        let mut attempts = 0;
        run(try_routes(
            Some(NODE),
            || {
                Some(Route::System(Box::new(
                    Proxy::all("http://proxy.invalid:80").unwrap(),
                )))
            },
            async |route| {
                attempts += 1;
                match route {
                    Route::Node(_) => {
                        let err = request_error(
                            Proxy::all("http://user:secret@localhost:99999").unwrap_err(),
                        );
                        assert!(!format!("{err:#}").contains("secret"));
                        Err(err)
                    }
                    Route::System(_) => Ok(()),
                    Route::Direct => panic!("unexpected direct connection"),
                }
            },
        ))?;
        assert_eq!(attempts, 2);
        Ok(())
    }
}
