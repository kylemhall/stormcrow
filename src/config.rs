//! All configuration comes from the environment. Every secret also accepts a
//! "_FILE" variant naming a file to read it from, for mounted secrets.

use std::net::IpAddr;
use std::time::Duration;

use url::Url;

use crate::crypto::SecretBox;

#[derive(Clone)]
pub struct Config {
    pub port: u16,
    pub metrics_port: u16,
    pub database_url: String,
    pub database_max_connections: u32,
    pub public_url: Url,
    pub oidc_issuer_url: String,
    pub oidc_client_id: String,
    pub oidc_client_secret: String,
    pub oidc_required_claim: String,
    pub oidc_required_claim_value: String,
    pub secret_box: SecretBox,
    pub trusted_proxies: Vec<IpNet>,
    pub siri_shortcut_url: Option<String>,
    pub session_idle: Duration,
    pub session_max: Duration,
    pub session_recheck: Duration,
}

impl Config {
    /// Cookies must be Secure whenever the public URL is https, which also
    /// allows the stricter "__Host-" cookie name.
    pub fn secure_cookies(&self) -> bool {
        self.public_url.scheme() == "https"
    }

    /// The public URL without a trailing slash.
    pub fn public_base(&self) -> String {
        self.public_url.as_str().trim_end_matches('/').to_string()
    }
}

#[derive(Debug, thiserror::Error)]
#[error("configuration: {0}")]
pub struct ConfigError(pub String);

/// Loads and validates the configuration, reporting every problem at once.
pub fn from_env() -> Result<Config, Vec<ConfigError>> {
    from_lookup(|name| std::env::var(name).ok())
}

/// The same as from_env, reading through a lookup function so tests don't
/// need to touch the process environment.
pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Config, Vec<ConfigError>> {
    let mut errors = Vec::new();
    let mut fail = |message: String| errors.push(ConfigError(message));

    let plain = |name: &str| lookup(name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let secret = |name: &str| -> Result<Option<String>, String> {
        let file_var = format!("{name}_FILE");
        match (plain(name), plain(&file_var)) {
            (Some(_), Some(_)) => Err(format!("set {name} or {file_var}, not both")),
            (Some(value), None) => Ok(Some(value)),
            (None, Some(path)) => std::fs::read_to_string(&path)
                .map(|v| Some(v.trim().to_string()))
                .map_err(|e| format!("{file_var}: cannot read {path}: {e}")),
            (None, None) => Ok(None),
        }
    };
    let number = |name: &str, default: u64| -> Result<u64, String> {
        match plain(name) {
            None => Ok(default),
            Some(v) => v.parse().map_err(|_| format!("{name} must be a whole number, not {v:?}")),
        }
    };

    let required_secret = |name: &str, fail: &mut dyn FnMut(String)| match secret(name) {
        Ok(Some(value)) => value,
        Ok(None) => {
            fail(format!("{name} (or {name}_FILE) is required"));
            String::new()
        }
        Err(e) => {
            fail(e);
            String::new()
        }
    };
    let database_url = required_secret("DATABASE_URL", &mut fail);
    let oidc_client_secret = required_secret("OIDC_CLIENT_SECRET", &mut fail);
    let encryption_key = required_secret("ENCRYPTION_KEY", &mut fail);

    let required = |name: &str, fail: &mut dyn FnMut(String)| {
        plain(name).unwrap_or_else(|| {
            fail(format!("{name} is required"));
            String::new()
        })
    };
    let public_url_raw = required("PUBLIC_URL", &mut fail);
    let oidc_issuer_url = required("OIDC_ISSUER_URL", &mut fail);
    let oidc_client_id = required("OIDC_CLIENT_ID", &mut fail);
    let oidc_required_claim_value = required("OIDC_REQUIRED_CLAIM_VALUE", &mut fail);
    let oidc_required_claim = plain("OIDC_REQUIRED_CLAIM").unwrap_or_else(|| "hd".into());

    let port = number("PORT", 8080).and_then(port_range("PORT")).unwrap_or_else(|e| {
        fail(e);
        0
    });
    let metrics_port = number("METRICS_PORT", 9090).and_then(port_range("METRICS_PORT")).unwrap_or_else(|e| {
        fail(e);
        0
    });
    if port != 0 && port == metrics_port {
        fail("PORT and METRICS_PORT must differ, so metrics are never served on the public port".into());
    }
    let database_max_connections = number("DATABASE_MAX_CONNECTIONS", 10).unwrap_or_else(|e| {
        fail(e);
        10
    }) as u32;
    let session_idle_days = number("SESSION_IDLE_DAYS", 14).unwrap_or_else(|e| {
        fail(e);
        14
    });
    let session_max_days = number("SESSION_MAX_DAYS", 30).unwrap_or_else(|e| {
        fail(e);
        30
    });

    let session_recheck_minutes = number("SESSION_RECHECK_MINUTES", 60).unwrap_or_else(|e| {
        fail(e);
        60
    });
    if session_recheck_minutes == 0 {
        fail("SESSION_RECHECK_MINUTES must be at least 1".into());
    }

    let public_url = match Url::parse(&public_url_raw) {
        Ok(url) if matches!(url.scheme(), "http" | "https") && url.path() == "/" => Some(url),
        Ok(_) => {
            fail("PUBLIC_URL must be an http or https origin with no path, like https://stormcrow.example.org".into());
            None
        }
        Err(_) if public_url_raw.is_empty() => None,
        Err(e) => {
            fail(format!("PUBLIC_URL is not a URL: {e}"));
            None
        }
    };
    if let Some(url) = &public_url
        && url.scheme() == "http"
        && !matches!(url.host_str(), Some("localhost" | "127.0.0.1"))
    {
        fail("PUBLIC_URL must use https unless the host is localhost".into());
    }
    if !oidc_issuer_url.is_empty() && Url::parse(&oidc_issuer_url).is_err() {
        fail(format!("OIDC_ISSUER_URL is not a URL: {oidc_issuer_url:?}"));
    }

    let secret_box = if encryption_key.is_empty() {
        None
    } else {
        SecretBox::from_base64(&encryption_key)
            .map_err(|e| fail(format!("ENCRYPTION_KEY: {e} (generate one with: openssl rand -base64 32)")))
            .ok()
    };

    let mut trusted_proxies = Vec::new();
    for entry in plain("TRUSTED_PROXIES").unwrap_or_default().split(',').map(str::trim).filter(|s| !s.is_empty()) {
        match entry.parse::<IpNet>() {
            Ok(net) => trusted_proxies.push(net),
            Err(e) => fail(format!("TRUSTED_PROXIES: {entry:?}: {e}")),
        }
    }

    let siri_shortcut_url = plain("SIRI_SHORTCUT_URL");
    if let Some(url) = &siri_shortcut_url
        && !url.starts_with("https://")
    {
        fail("SIRI_SHORTCUT_URL must be an https link".into());
    }

    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(Config {
        port: port as u16,
        metrics_port: metrics_port as u16,
        database_url,
        database_max_connections,
        public_url: public_url.expect("checked above"),
        oidc_issuer_url,
        oidc_client_id,
        oidc_client_secret,
        oidc_required_claim,
        oidc_required_claim_value,
        secret_box: secret_box.expect("checked above"),
        trusted_proxies,
        siri_shortcut_url,
        session_idle: Duration::from_secs(session_idle_days * 86_400),
        session_max: Duration::from_secs(session_max_days * 86_400),
        session_recheck: Duration::from_secs(session_recheck_minutes * 60),
    })
}

fn port_range(name: &'static str) -> impl Fn(u64) -> Result<u64, String> {
    move |port| if (1..=65535).contains(&port) { Ok(port) } else { Err(format!("{name} must be 1 to 65535")) }
}

/// An IPv4 or IPv6 network in CIDR notation; a bare address is a single host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IpNet {
    addr: IpAddr,
    prefix: u8,
}

impl IpNet {
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, ip) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                let mask = u32::MAX.checked_shl(32 - u32::from(self.prefix)).unwrap_or(0);
                u32::from(net) & mask == u32::from(ip) & mask
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                let mask = u128::MAX.checked_shl(128 - u32::from(self.prefix)).unwrap_or(0);
                u128::from(net) & mask == u128::from(ip) & mask
            }
            _ => false,
        }
    }
}

impl std::str::FromStr for IpNet {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (addr, prefix) = match s.split_once('/') {
            Some((addr, prefix)) => (addr, Some(prefix)),
            None => (s, None),
        };
        let addr: IpAddr = addr.parse().map_err(|_| "not an IP address".to_string())?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = match prefix {
            None => max,
            Some(p) => p.parse::<u8>().ok().filter(|p| *p <= max).ok_or("bad prefix length")?,
        };
        Ok(IpNet { addr, prefix })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn base() -> HashMap<&'static str, String> {
        HashMap::from([
            ("DATABASE_URL", "postgres://x".into()),
            ("PUBLIC_URL", "https://stormcrow.example.org".into()),
            ("OIDC_ISSUER_URL", "https://accounts.google.com".into()),
            ("OIDC_CLIENT_ID", "client".into()),
            ("OIDC_CLIENT_SECRET", "secret".into()),
            ("OIDC_REQUIRED_CLAIM_VALUE", "bywatersolutions.com".into()),
            ("ENCRYPTION_KEY", "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=".into()),
        ])
    }

    fn load(env: &HashMap<&'static str, String>) -> Result<Config, Vec<ConfigError>> {
        from_lookup(|name| env.get(name).cloned())
    }

    fn errors(env: &HashMap<&'static str, String>) -> String {
        load(env)
            .err()
            .expect("expected configuration errors")
            .iter()
            .map(|e| e.0.clone())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn defaults() {
        let config = load(&base()).unwrap();
        assert_eq!(config.port, 8080);
        assert_eq!(config.metrics_port, 9090);
        assert_eq!(config.oidc_required_claim, "hd");
        assert!(config.secure_cookies());
        assert_eq!(config.public_base(), "https://stormcrow.example.org");
    }

    #[test]
    fn reports_every_missing_variable_at_once() {
        let message = errors(&HashMap::new());
        for name in [
            "DATABASE_URL",
            "OIDC_CLIENT_SECRET",
            "ENCRYPTION_KEY",
            "PUBLIC_URL",
            "OIDC_ISSUER_URL",
            "OIDC_CLIENT_ID",
            "OIDC_REQUIRED_CLAIM_VALUE",
        ] {
            assert!(message.contains(name), "{name} missing from:\n{message}");
        }
    }

    #[test]
    fn rejects_bad_values() {
        let mut env = base();
        env.insert("PUBLIC_URL", "http://stormcrow.example.org".into());
        assert!(errors(&env).contains("must use https"));
        env.insert("PUBLIC_URL", "https://example.org/app".into());
        assert!(errors(&env).contains("no path"));

        let mut env = base();
        env.insert("ENCRYPTION_KEY", "tooshort".into());
        assert!(errors(&env).contains("ENCRYPTION_KEY"));

        let mut env = base();
        env.insert("METRICS_PORT", "8080".into());
        assert!(errors(&env).contains("must differ"));

        let mut env = base();
        env.insert("TRUSTED_PROXIES", "10.0.0.0/8, nonsense".into());
        assert!(errors(&env).contains("nonsense"));
    }

    #[test]
    fn localhost_may_use_http() {
        let mut env = base();
        env.insert("PUBLIC_URL", "http://localhost:8080".into());
        assert!(!load(&env).unwrap().secure_cookies());
    }

    #[test]
    fn secret_files() {
        let dir = std::env::temp_dir().join(format!("stormcrow-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("secret");
        std::fs::write(&path, "from-a-file\n").unwrap();
        let mut env = base();
        env.remove("OIDC_CLIENT_SECRET");
        env.insert("OIDC_CLIENT_SECRET_FILE", path.display().to_string());
        assert_eq!(load(&env).unwrap().oidc_client_secret, "from-a-file");
        env.insert("OIDC_CLIENT_SECRET", "both".into());
        assert!(errors(&env).contains("not both"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ip_networks() {
        let net: IpNet = "10.0.0.0/8".parse().unwrap();
        assert!(net.contains("10.1.2.3".parse().unwrap()));
        assert!(!net.contains("11.0.0.1".parse().unwrap()));
        let host: IpNet = "172.18.0.5".parse().unwrap();
        assert!(host.contains("172.18.0.5".parse().unwrap()));
        assert!(!host.contains("172.18.0.6".parse().unwrap()));
        let v6: IpNet = "fd00::/8".parse().unwrap();
        assert!(v6.contains("fd12::1".parse().unwrap()));
        let all: IpNet = "0.0.0.0/0".parse().unwrap();
        assert!(all.contains("8.8.8.8".parse().unwrap()));
        assert!("10.0.0.0/33".parse::<IpNet>().is_err());
    }
}
