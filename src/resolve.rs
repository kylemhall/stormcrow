//! Turns a pasted URL into a labelled link value.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use crate::model::{FieldValue, RESOLVER_REGEX, RESOLVER_SLACK, RESOLVER_ZOHO_DESK, ResolverSpec};

#[derive(Debug, thiserror::Error)]
pub enum ResolveError {
    #[error("{0}")]
    NoMatch(String),
    #[error("Zoho Desk credentials are not configured")]
    NotConfigured,
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Upstream(String),
}

/// Labels a URL the way a field's resolver spec asks. A missing or empty
/// spec labels a link with its own URL.
pub async fn resolve(
    spec: Option<&ResolverSpec>,
    url: &str,
    zoho: &ZohoDesk,
    zoho_credentials: Option<&ZohoCredentials>,
) -> Result<FieldValue, ResolveError> {
    let Some(spec) = spec.filter(|spec| !spec.kind.is_empty()) else {
        return Ok(FieldValue::link(url, url));
    };
    match spec.kind.as_str() {
        RESOLVER_REGEX => regex_label(&spec.pattern, &spec.label, url),
        RESOLVER_SLACK => slack_label(url),
        RESOLVER_ZOHO_DESK => zoho.resolve(zoho_credentials.ok_or(ResolveError::NotConfigured)?, url).await,
        other => Err(ResolveError::Invalid(format!("unknown resolver type {other:?}"))),
    }
}

/// Labels a URL by matching a pattern and expanding a template with ${0},
/// ${1} or ${name} references. An empty template means ${0}.
pub fn regex_label(pattern: &str, template: &str, url: &str) -> Result<FieldValue, ResolveError> {
    if pattern.is_empty() {
        return Err(ResolveError::Invalid("regex resolver needs a pattern".into()));
    }
    let re = Regex::new(pattern).map_err(|e| ResolveError::Invalid(format!("regex resolver: {e}")))?;
    let template = if template.is_empty() { "${0}" } else { template };
    let captures = re.captures(url).ok_or_else(|| ResolveError::NoMatch(format!("{url:?} doesn't match {pattern}")))?;
    let mut label = String::new();
    captures.expand(template, &mut label);
    Ok(FieldValue::link(url, label))
}

static SLACK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^https://[^/]+\.slack\.com/archives/([A-Za-z0-9]+)/p(\d{10})(\d{6})").unwrap());

/// Labels a Slack message permalink with its channel id and timestamp. No
/// API call is made; the user can overwrite the label.
pub fn slack_label(url: &str) -> Result<FieldValue, ResolveError> {
    let m = SLACK_RE
        .captures(url)
        .ok_or_else(|| ResolveError::NoMatch(format!("{url:?} is not a Slack message permalink")))?;
    Ok(FieldValue::link(url, format!("{}/{}.{}", &m[1], &m[2], &m[3])))
}

pub const DEFAULT_ZOHO_ACCOUNTS_URL: &str = "https://accounts.zoho.com";
pub const DEFAULT_ZOHO_DESK_URL: &str = "https://desk.zoho.com";
pub const DEFAULT_ZOHO_ORG_ID: &str = "868351381";
pub const DEFAULT_ZOHO_PROJECTS_URL: &str = "https://projects.zoho.com";

/// One user's Zoho API credentials, for Desk and Projects. Stored encrypted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZohoCredentials {
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: String,
    #[serde(default)]
    pub accounts_url: String,
    #[serde(default)]
    pub desk_url: String,
    #[serde(default)]
    pub org_id: String,
    #[serde(default)]
    pub projects_url: String,
    /// Empty means the only portal the person belongs to.
    #[serde(default)]
    pub portal_id: String,
}

impl ZohoCredentials {
    pub fn with_defaults(mut self) -> Self {
        if self.accounts_url.trim().is_empty() {
            self.accounts_url = DEFAULT_ZOHO_ACCOUNTS_URL.into();
        }
        if self.desk_url.trim().is_empty() {
            self.desk_url = DEFAULT_ZOHO_DESK_URL.into();
        }
        if self.org_id.trim().is_empty() {
            self.org_id = DEFAULT_ZOHO_ORG_ID.into();
        }
        if self.projects_url.trim().is_empty() {
            self.projects_url = DEFAULT_ZOHO_PROJECTS_URL.into();
        }
        self
    }

    pub fn is_complete(&self) -> bool {
        !self.client_id.is_empty() && !self.client_secret.is_empty() && !self.refresh_token.is_empty()
    }

    // Keys the access token cache, so a change of credentials never reuses an old token
    fn cache_key(&self) -> [u8; 32] {
        Sha256::new()
            .chain_update(&self.accounts_url)
            .chain_update([0])
            .chain_update(&self.client_id)
            .chain_update([0])
            .chain_update(&self.refresh_token)
            .finalize()
            .into()
    }
}

static ZOHO_ID_RES: LazyLock<[Regex; 2]> =
    LazyLock::new(|| [Regex::new(r"/tickets/details/(\d+)").unwrap(), Regex::new(r"#Cases/dv/(\d+)").unwrap()]);

/// Pulls the internal ticket id out of an agent or legacy ShowHomePage URL.
pub fn parse_zoho_ticket_id(url: &str) -> Option<&str> {
    ZOHO_ID_RES.iter().find_map(|re| re.captures(url).map(|m| m.get(1).unwrap().as_str()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZohoService {
    Desk,
    Projects,
}

impl ZohoService {
    fn name(self) -> &'static str {
        match self {
            ZohoService::Desk => "zoho desk",
            ZohoService::Projects => "zoho projects",
        }
    }
}

/// Calls Zoho Desk and Projects with each person's own credentials. Access
/// tokens are cached in this process only; losing the cache costs one extra
/// token request, so correctness never depends on it.
pub struct ZohoDesk {
    http: reqwest::Client,
    tokens: Mutex<HashMap<[u8; 32], (String, Instant)>>,
}

impl ZohoDesk {
    pub fn new(http: reqwest::Client) -> Self {
        ZohoDesk { http, tokens: Mutex::new(HashMap::new()) }
    }

    /// Labels a ticket URL as "<ticket number>: <subject>".
    pub async fn resolve(&self, credentials: &ZohoCredentials, url: &str) -> Result<FieldValue, ResolveError> {
        let id = parse_zoho_ticket_id(url)
            .ok_or_else(|| ResolveError::NoMatch(format!("{url:?} doesn't look like a Zoho Desk ticket URL")))?;
        let credentials = credentials.clone().with_defaults();
        if !credentials.is_complete() {
            return Err(ResolveError::NotConfigured);
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Ticket {
            ticket_number: String,
            subject: String,
        }
        let ticket: Ticket = self
            .get(&credentials, ZohoService::Desk, &format!("/api/v1/tickets/{id}"), &[])
            .await?
            .ok_or_else(|| ResolveError::Upstream("zoho desk: the ticket came back empty".into()))?;
        Ok(FieldValue::link(url, format!("{}: {}", ticket.ticket_number, ticket.subject)))
    }

    /// Proves the credentials work by fetching a fresh access token.
    pub async fn test(&self, credentials: &ZohoCredentials) -> Result<(), ResolveError> {
        let credentials = credentials.clone().with_defaults();
        if !credentials.is_complete() {
            return Err(ResolveError::NotConfigured);
        }
        self.access_token(&credentials, true).await.map(|_| ())
    }

    /// GETs a Zoho API path with the person's access token, refreshing the
    /// token once if Zoho says it has expired. Any HTTP status is returned to
    /// the caller, so it can tell "not found" from a failure.
    pub async fn fetch(
        &self,
        credentials: &ZohoCredentials,
        service: ZohoService,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<(reqwest::StatusCode, Vec<u8>), ResolveError> {
        let base = match service {
            ZohoService::Desk => &credentials.desk_url,
            ZohoService::Projects => &credentials.projects_url,
        };
        let name = service.name();
        for attempt in 0..2 {
            let token = self.access_token(credentials, attempt > 0).await?;
            let mut request = self
                .http
                .get(format!("{}{path}", base.trim_end_matches('/')))
                .query(query)
                .header("Authorization", format!("Zoho-oauthtoken {token}"))
                .timeout(Duration::from_secs(15));
            if service == ZohoService::Desk {
                request = request.header("orgId", &credentials.org_id);
            }
            let response = request.send().await.map_err(|e| ResolveError::Upstream(format!("{name}: {e}")))?;
            let status = response.status();
            if status == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
                continue;
            }
            let body = response.bytes().await.map_err(|e| ResolveError::Upstream(format!("{name}: {e}")))?;
            return Ok((status, body.to_vec()));
        }
        Err(ResolveError::Upstream(format!("{name}: still unauthorized after refreshing the access token")))
    }

    /// GETs and decodes a Zoho API path. An empty answer (204) is None.
    pub async fn get<T: serde::de::DeserializeOwned>(
        &self,
        credentials: &ZohoCredentials,
        service: ZohoService,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<Option<T>, ResolveError> {
        let (status, body) = self.fetch(credentials, service, path, query).await?;
        upstream_json(service, path, status, &body)
    }

    async fn access_token(&self, credentials: &ZohoCredentials, force: bool) -> Result<String, ResolveError> {
        let key = credentials.cache_key();
        let mut tokens = self.tokens.lock().await;
        if !force
            && let Some((token, expiry)) = tokens.get(&key)
            && Instant::now() < *expiry
        {
            return Ok(token.clone());
        }
        let response = self
            .http
            .post(format!("{}/oauth/v2/token", credentials.accounts_url.trim_end_matches('/')))
            .form(&[
                ("grant_type", "refresh_token"),
                ("client_id", &credentials.client_id),
                ("client_secret", &credentials.client_secret),
                ("refresh_token", &credentials.refresh_token),
            ])
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| ResolveError::Upstream(format!("zoho oauth: {e}")))?;
        let status = response.status();
        let body = response.bytes().await.map_err(|e| ResolveError::Upstream(format!("zoho oauth: {e}")))?;
        #[derive(Deserialize)]
        struct TokenResponse {
            #[serde(default)]
            access_token: String,
            #[serde(default)]
            expires_in: u64,
            #[serde(default)]
            error: String,
        }
        let parsed: TokenResponse = serde_json::from_slice(&body)
            .map_err(|_| ResolveError::Upstream(format!("zoho oauth: {status}: {}", excerpt(&body))))?;
        if !parsed.error.is_empty() {
            return Err(ResolveError::Upstream(format!("zoho oauth: {}", parsed.error)));
        }
        if parsed.access_token.is_empty() {
            return Err(ResolveError::Upstream(format!("zoho oauth: {status}: no access_token in response")));
        }
        let ttl = if parsed.expires_in <= 120 { 55 * 60 } else { parsed.expires_in };
        tokens.insert(key, (parsed.access_token.clone(), Instant::now() + Duration::from_secs(ttl - 60)));
        Ok(parsed.access_token)
    }
}

/// Decodes a Zoho answer, turning an error status into an error that quotes
/// the start of the body.
pub fn upstream_json<T: serde::de::DeserializeOwned>(
    service: ZohoService,
    path: &str,
    status: reqwest::StatusCode,
    body: &[u8],
) -> Result<Option<T>, ResolveError> {
    let name = service.name();
    if status == reqwest::StatusCode::NO_CONTENT {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(ResolveError::Upstream(format!("{name}: GET {path}: {status}: {}", excerpt(body))));
    }
    serde_json::from_slice(body).map(Some).map_err(|e| ResolveError::Upstream(format!("{name}: GET {path}: {e}")))
}

fn excerpt(body: &[u8]) -> String {
    let s = String::from_utf8_lossy(body);
    let s = s.trim();
    match s.char_indices().nth(200) {
        Some((cut, _)) => format!("{}...", &s[..cut]),
        None => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use axum::extract::{Form, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::{IntoResponse, Response};
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde_json::json;

    use super::*;

    #[test]
    fn regex() {
        let v =
            regex_label("session_[A-Za-z0-9]+", "", "https://claude.ai/code/session_013EAUBh6LrKSPfn237WAbVx").unwrap();
        assert_eq!(v.label, "session_013EAUBh6LrKSPfn237WAbVx");
        assert_eq!(v.url, "https://claude.ai/code/session_013EAUBh6LrKSPfn237WAbVx");

        let v = regex_label(r"pull/(?P<num>\d+)", "PR #${num} (${1})", "https://github.com/x/y/pull/42").unwrap();
        assert_eq!(v.label, "PR #42 (42)");

        assert!(regex_label(r"pull/(\d+)", "", "https://example.com").is_err());
        assert!(regex_label("", "", "x").is_err());
        assert!(regex_label("(", "", "x").is_err());
    }

    #[test]
    fn slack() {
        let v =
            slack_label("https://bywater.slack.com/archives/C01ABCDEF/p1694000000000100?thread_ts=1693999999.000000")
                .unwrap();
        assert_eq!(v.label, "C01ABCDEF/1694000000.000100");
        assert!(slack_label("https://bywater.slack.com/team/U123").is_err());
    }

    #[test]
    fn zoho_ticket_ids() {
        let cases = [
            (
                "https://desk.zoho.com/agent/bywatersolutions/bywater-solutions/tickets/details/1025376000123456789",
                Some("1025376000123456789"),
            ),
            (
                "https://desk.zoho.com/support/bywatersolutions/ShowHomePage.do#Cases/dv/1025376000123456789",
                Some("1025376000123456789"),
            ),
            (
                "https://desk.zoho.com/agent/bywatersolutions/bywater-solutions/tickets/details/1025376000123456789?x=1",
                Some("1025376000123456789"),
            ),
            ("https://desk.zoho.com/agent/bywatersolutions/bywater-solutions/tickets/list", None),
            ("https://example.com", None),
        ];
        for (url, want) in cases {
            assert_eq!(parse_zoho_ticket_id(url), want, "{url}");
        }
    }

    #[tokio::test]
    async fn spec_dispatch() {
        let zoho = ZohoDesk::new(reqwest::Client::new());
        let v = resolve(None, "https://x", &zoho, None).await.unwrap();
        assert_eq!(v.label, "https://x", "no resolver labels a link with its URL");
        let v = resolve(Some(&ResolverSpec::default()), "https://x", &zoho, None).await.unwrap();
        assert_eq!(v.label, "https://x", "an empty resolver labels a link with its URL");
        let zoho_spec = ResolverSpec { kind: RESOLVER_ZOHO_DESK.into(), ..Default::default() };
        let err = resolve(Some(&zoho_spec), "https://desk.zoho.com/agent/o/d/tickets/details/1", &zoho, None)
            .await
            .unwrap_err();
        assert!(matches!(err, ResolveError::NotConfigured));
        let jira = ResolverSpec { kind: "jira".into(), ..Default::default() };
        assert!(resolve(Some(&jira), "https://x", &zoho, None).await.is_err());
    }

    #[derive(Default)]
    struct Fake {
        token_calls: AtomicU32,
        reject_next: AtomicBool,
    }

    async fn token(
        State(fake): State<Arc<Fake>>,
        Form(form): Form<HashMap<String, String>>,
    ) -> Json<serde_json::Value> {
        let get = |k: &str| form.get(k).map(String::as_str).unwrap_or_default();
        if get("grant_type") != "refresh_token"
            || get("client_id") != "id"
            || get("client_secret") != "sec"
            || get("refresh_token") != "tok"
        {
            return Json(json!({"error": "invalid_client"}));
        }
        let n = fake.token_calls.fetch_add(1, Ordering::SeqCst) + 1;
        Json(json!({"access_token": format!("at{n}"), "expires_in": 3600}))
    }

    async fn ticket(State(fake): State<Arc<Fake>>, headers: HeaderMap) -> Response {
        let header = |k: &str| headers.get(k).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
        if header("orgId") != "868351381" {
            return (StatusCode::BAD_REQUEST, "missing orgId").into_response();
        }
        if fake.reject_next.swap(false, Ordering::SeqCst) || !header("Authorization").starts_with("Zoho-oauthtoken at")
        {
            return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
        }
        Json(json!({"ticketNumber": "218444", "subject": "SIP holds"})).into_response()
    }

    #[tokio::test]
    async fn zoho_desk() {
        let fake = Arc::new(Fake::default());
        let app = Router::new()
            .route("/oauth/v2/token", post(token))
            .route("/api/v1/tickets/{id}", get(ticket))
            .with_state(fake.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let mut credentials = ZohoCredentials {
            client_id: "id".into(),
            client_secret: "sec".into(),
            refresh_token: "tok".into(),
            accounts_url: base.clone(),
            desk_url: base.clone(),
            ..Default::default()
        };
        let zoho = ZohoDesk::new(reqwest::Client::new());

        let v = zoho.resolve(&credentials, "https://desk.zoho.com/agent/o/d/tickets/details/1025376000123456789").await;
        assert_eq!(v.unwrap().label, "218444: SIP holds");
        let v = zoho.resolve(&credentials, "https://desk.zoho.com/support/o/ShowHomePage.do#Cases/dv/1").await;
        assert_eq!(v.unwrap().label, "218444: SIP holds");
        assert_eq!(fake.token_calls.load(Ordering::SeqCst), 1, "the access token should be cached");

        fake.reject_next.store(true, Ordering::SeqCst);
        zoho.resolve(&credentials, "https://desk.zoho.com/agent/o/d/tickets/details/1").await.unwrap();
        assert_eq!(fake.token_calls.load(Ordering::SeqCst), 2, "a 401 should refresh the token once");

        assert!(zoho.resolve(&credentials, "https://example.com/not-a-ticket").await.is_err());

        zoho.test(&credentials).await.unwrap();
        credentials.refresh_token = "wrong".into();
        let err = zoho.test(&credentials).await.unwrap_err();
        assert!(err.to_string().contains("invalid_client"), "{err}");
        credentials.refresh_token = String::new();
        let err = zoho.resolve(&credentials, "https://desk.zoho.com/agent/o/d/tickets/details/1").await.unwrap_err();
        assert!(matches!(err, ResolveError::NotConfigured));
    }
}
