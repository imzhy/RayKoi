//! One-shot HTTPS requests on the existing subscription and node-check workers.
use anyhow::{Context, Result, anyhow};
use reqwest::{Client, ClientBuilder};
use std::time::Duration;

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

// Never attach a reqwest error to an anyhow chain. It can include a private
// subscription URL, a query token or a proxy address with credentials.
pub fn request_error(error: reqwest::Error) -> anyhow::Error {
    if error.is_timeout() {
        anyhow!("网络请求超时")
    } else if error.is_connect() {
        anyhow!("网络连接或 TLS 证书验证失败")
    } else {
        anyhow!("网络请求失败，请检查地址和网络")
    }
}
