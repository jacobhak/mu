use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Installs rustls' process-default crypto provider (aws-lc-rs). reqwest is built with
/// `rustls-no-provider`, so a client built before this call panics. Idempotent.
pub fn install_crypto() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
}

/// The HTTP client every provider request uses: a connect timeout and no redirects, so a request
/// that carries a key never follows one to another host. Callers set their own overall timeout.
pub(crate) fn http_client() -> reqwest::Result<reqwest::Client> {
    install_crypto();
    reqwest::Client::builder().connect_timeout(CONNECT_TIMEOUT).redirect(reqwest::redirect::Policy::none()).build()
}

/// The host (and port) of a URL, for naming a peer in errors.
pub(crate) fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or(rest).to_string()
}

pub(crate) use mu_base::custom::validate_url;
