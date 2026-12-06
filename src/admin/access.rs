use axum::http::HeaderMap;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const JWT_HEADER: &str = "cf-access-jwt-assertion";
const CERTS_TTL: Duration = Duration::from_secs(3600);
const DEFAULT_ADMIN_DISPLAY_TIMEZONE: &str = "America/Denver";

#[derive(Clone)]
pub struct CfAccessConfig {
    issuer: String,
    aud: String,
    allowed_email: String,
    /// IANA timezone for admin “Updated” clock (from `BONES_ADMIN_TIMEZONE`).
    pub display_timezone: String,
    certs_url: String,
    http: reqwest::Client,
    cache: Arc<Mutex<KeyCache>>,
}

#[derive(Default)]
struct KeyCache {
    fetched_at: Option<Instant>,
    by_kid: HashMap<String, DecodingKey>,
}

#[derive(Debug, Deserialize)]
struct CfCerts {
    #[serde(default)]
    public_certs: Vec<CfPublicCert>,
}

#[derive(Debug, Deserialize)]
struct CfPublicCert {
    kid: String,
    cert: String,
}

#[derive(Debug, Deserialize)]
struct CfClaims {
    #[serde(default)]
    email: Option<String>,
    aud: serde_json::Value,
    iss: String,
}

impl CfAccessConfig {
    pub fn from_env() -> Option<Self> {
        let aud = env_nonempty("BONES_CF_ACCESS_AUD")?;
        let team = env_nonempty("BONES_CF_ACCESS_TEAM")?;
        let allowed_email = env_nonempty("BONES_ADMIN_EMAIL")?;
        let issuer = team_domain(&team);
        let http = match reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
        {
            Ok(client) => client,
            Err(err) => {
                tracing::warn!("admin disabled: Cloudflare Access HTTP client: {err}");
                return None;
            }
        };
        Some(Self {
            certs_url: format!("{issuer}/cdn-cgi/access/certs"),
            issuer,
            aud,
            allowed_email,
            display_timezone: admin_display_timezone_from_env(),
            http,
            cache: Arc::new(Mutex::new(KeyCache::default())),
        })
    }

    pub async fn authorize(&self, headers: &HeaderMap) -> bool {
        let Some(token) = jwt_from_headers(headers) else {
            return false;
        };
        match self.verify(token).await {
            Ok(email) => email.eq_ignore_ascii_case(&self.allowed_email),
            Err(err) => {
                tracing::debug!("admin Cloudflare Access JWT rejected: {err}");
                false
            }
        }
    }

    async fn verify(&self, token: &str) -> Result<String, String> {
        let header = decode_header(token).map_err(|e| e.to_string())?;
        let kid = header.kid.ok_or_else(|| "missing kid".to_string())?;
        let key = self.decoding_key(&kid).await?;
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&[self.issuer.as_str()]);
        validation.set_audience(&[self.aud.as_str()]);
        validation.leeway = 60;
        let data = decode::<CfClaims>(token, &key, &validation).map_err(|e| e.to_string())?;
        if !aud_matches(&data.claims.aud, &self.aud) {
            return Err("aud mismatch".into());
        }
        if data.claims.iss != self.issuer {
            return Err("iss mismatch".into());
        }
        data.claims
            .email
            .filter(|e| !e.is_empty())
            .ok_or_else(|| "missing email claim".into())
    }

    async fn decoding_key(&self, kid: &str) -> Result<DecodingKey, String> {
        if let Some(key) = self.cached_key(kid) {
            return Ok(key);
        }
        self.refresh_keys().await?;
        self.cached_key(kid)
            .ok_or_else(|| format!("no cert for kid {kid}"))
    }

    fn cached_key(&self, kid: &str) -> Option<DecodingKey> {
        let cache = self.cache.lock().ok()?;
        if cache.fetched_at.is_some_and(|t| t.elapsed() < CERTS_TTL) {
            return cache.by_kid.get(kid).cloned();
        }
        None
    }

    async fn refresh_keys(&self) -> Result<(), String> {
        let resp = self
            .http
            .get(&self.certs_url)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("certs HTTP {}", resp.status()));
        }
        let body: CfCerts = resp.json().await.map_err(|e| e.to_string())?;
        let mut by_kid = HashMap::new();
        for entry in body.public_certs {
            let key =
                DecodingKey::from_rsa_pem(entry.cert.as_bytes()).map_err(|e| e.to_string())?;
            by_kid.insert(entry.kid, key);
        }
        if by_kid.is_empty() {
            return Err("no public_certs in response".into());
        }
        let mut cache = self.cache.lock().map_err(|_| "cache lock".to_string())?;
        cache.by_kid = by_kid;
        cache.fetched_at = Some(Instant::now());
        Ok(())
    }
}

fn jwt_from_headers(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(JWT_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn admin_display_timezone_from_env() -> String {
    admin_display_timezone(env_nonempty("BONES_ADMIN_TIMEZONE"))
}

fn admin_display_timezone(raw: Option<String>) -> String {
    raw.map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_ADMIN_DISPLAY_TIMEZONE.to_string())
}

fn env_nonempty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn team_domain(team: &str) -> String {
    let team = team.trim().trim_end_matches('/');
    if team.starts_with("https://") {
        team.to_string()
    } else if team.ends_with(".cloudflareaccess.com") {
        format!("https://{team}")
    } else {
        format!("https://{team}.cloudflareaccess.com")
    }
}

pub fn aud_matches(aud: &serde_json::Value, expected: &str) -> bool {
    match aud {
        serde_json::Value::String(s) => s == expected,
        serde_json::Value::Array(items) => items.iter().any(|v| v.as_str() == Some(expected)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn team_domain_formats() {
        assert_eq!(team_domain("acme"), "https://acme.cloudflareaccess.com");
        assert_eq!(
            team_domain("https://acme.cloudflareaccess.com"),
            "https://acme.cloudflareaccess.com"
        );
    }

    #[test]
    fn admin_display_timezone_defaults_and_parses() {
        assert_eq!(admin_display_timezone(None), "America/Denver");
        assert_eq!(
            admin_display_timezone(Some("Europe/London".into())),
            "Europe/London"
        );
        assert_eq!(admin_display_timezone(Some("  ".into())), "America/Denver");
    }

    #[test]
    fn aud_matches_string_or_array() {
        assert!(aud_matches(&serde_json::json!("abc"), "abc"));
        assert!(aud_matches(&serde_json::json!(["x", "abc"]), "abc"));
        assert!(!aud_matches(&serde_json::json!("other"), "abc"));
    }
}
