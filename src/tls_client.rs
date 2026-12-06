//! Outbound HTTPS for the scratch image (CA bundle shipped in the Dockerfile).

pub const DEFAULT_CA_BUNDLE: &str = "/etc/ssl/certs/ca-certificates.crt";

pub(crate) fn build_http_client(
) -> Result<reqwest::Client, Box<dyn std::error::Error + Send + Sync>> {
    let path = std::env::var("SSL_CERT_FILE").unwrap_or_else(|_| DEFAULT_CA_BUNDLE.to_string());
    let pem = std::fs::read(&path).map_err(|err| format!("read CA bundle at {path}: {err}"))?;
    let roots = reqwest::Certificate::from_pem_bundle(&pem)?;
    Ok(reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .tls_certs_only(roots)
        .build()?)
}