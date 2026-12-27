//! Connections other than WhatsApp's own: Google when the user asks for a translation or
//! summary, GitHub to look for a newer version, OpenStreetMap to choose a place, and the
//! pages of links that the user sends.
use std::{sync::Arc, time::Duration};

/// `redirects` is how many other addresses the answer may come from.
pub fn agent(redirects: u32, timeout: Duration) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig};
    // The one the WhatsApp library uses: another would only make the app larger.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = TlsConfig::builder()
        .unversioned_rustls_crypto_provider(provider)
        .root_certs(RootCerts::WebPki);
    ureq::Agent::config_builder()
        .tls_config(tls.build())
        .https_only(true)
        .max_redirects(redirects)
        .http_status_as_error(false)
        .user_agent(concat!("Walrust/", env!("CARGO_PKG_VERSION")))
        .timeout_global(Some(timeout))
        .build()
        .into()
}
