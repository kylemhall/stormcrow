//! Sessions, the signed-in user extractor, CSRF protection, and the
//! sign-in routes.

pub mod oidc;

use axum::Router;
use axum::extract::{FromRequestParts, Query, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use serde::Deserialize;
use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::app::SharedState;
use crate::config::Config;
use crate::crypto::{random_token, token_hash};
use crate::error::{AppError, AppResult};

/// The header every state-changing request with a session cookie must send.
/// A page on another site can't add a custom header without a CORS
/// preflight, which this server never approves, so this stops CSRF.
pub const CSRF_HEADER: &str = "x-stormcrow";

pub fn cookie_name(config: &Config) -> &'static str {
    if config.secure_cookies() { "__Host-stormcrow" } else { "stormcrow" }
}

/// The signed-in user making a request.
#[derive(Clone, Debug)]
pub struct CurrentUser {
    pub id: Uuid,
    pub name: String,
    pub email: String,
}

impl FromRequestParts<SharedState> for CurrentUser {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &SharedState) -> Result<Self, Self::Rejection> {
        let token = session_cookie(&parts.headers, cookie_name(&state.config)).ok_or(AppError::Unauthorized)?;
        let row: Option<(Uuid, String, String, OffsetDateTime)> = sqlx::query_as(
            "SELECT u.id, u.name, u.email, s.last_used_at
               FROM sessions s JOIN users u ON u.id = s.user_id
              WHERE s.token_hash = $1 AND s.expires_at > now() AND s.last_used_at > now() - make_interval(secs => $2)",
        )
        .bind(token_hash(&token))
        .bind(state.config.session_idle.as_secs_f64())
        .fetch_optional(&state.pool)
        .await?;
        let (id, name, email, last_used_at) = row.ok_or(AppError::Unauthorized)?;

        // Touching the session on every request would turn every read into a write
        if OffsetDateTime::now_utc() - last_used_at > time::Duration::minutes(5) {
            sqlx::query("UPDATE sessions SET last_used_at = now() WHERE token_hash = $1")
                .bind(token_hash(&token))
                .execute(&state.pool)
                .await?;
        }
        Ok(CurrentUser { id, name, email })
    }
}

fn session_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value.to_string())
}

pub async fn csrf_guard(State(state): State<SharedState>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let needs_header = !matches!(*request.method(), Method::GET | Method::HEAD | Method::OPTIONS)
        && (path.starts_with("/api/") || path.starts_with("/auth/"))
        && path != "/api/v1/capture";
    let has_header = request.headers().get(CSRF_HEADER).is_some_and(|value| value == "1");
    if needs_header && !has_header {
        tracing::warn!(
            path,
            cookie = session_cookie(request.headers(), cookie_name(&state.config)).is_some(),
            "missing CSRF header"
        );
        return AppError::Forbidden(format!("missing the {CSRF_HEADER} header")).into_response();
    }
    next.run(request).await
}

/// Inserts or refreshes a user from their identity provider profile. New
/// users start with the default custom fields.
pub async fn upsert_user(pool: &PgPool, issuer: &str, subject: &str, email: &str, name: &str) -> sqlx::Result<Uuid> {
    let field_defs = serde_json::to_value(crate::fields::defaults()).expect("field definitions serialize");
    sqlx::query_scalar(
        "INSERT INTO users (id, issuer, subject, email, name, field_defs) VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (issuer, subject) DO UPDATE SET email = EXCLUDED.email, name = EXCLUDED.name, last_seen_at = now()
         RETURNING id",
    )
    .bind(Uuid::new_v4())
    .bind(issuer)
    .bind(subject)
    .bind(email)
    .bind(name)
    .bind(field_defs)
    .fetch_one(pool)
    .await
}

/// Starts a session and returns the cookie value to hand to the browser.
pub async fn create_session(pool: &PgPool, config: &Config, user_id: Uuid) -> sqlx::Result<String> {
    let token = random_token("", 32);
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, expires_at) VALUES ($1, $2, now() + make_interval(secs => $3))",
    )
    .bind(token_hash(&token))
    .bind(user_id)
    .bind(config.session_max.as_secs_f64())
    .execute(pool)
    .await?;
    Ok(token)
}

fn session_set_cookie(config: &Config, token: &str, max_age: u64) -> HeaderValue {
    let secure = if config.secure_cookies() { "; Secure" } else { "" };
    HeaderValue::from_str(&format!(
        "{}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}",
        cookie_name(config)
    ))
    .expect("cookie values are base64 and always valid header text")
}

pub fn router() -> Router<SharedState> {
    Router::new()
        .route("/auth/login", get(login))
        .route("/auth/callback", get(callback))
        .route("/auth/logout", post(logout))
}

#[derive(Deserialize)]
struct LoginQuery {
    return_to: Option<String>,
}

/// Only same-site paths are allowed, so the sign-in flow can't be used to
/// send someone to another site.
fn safe_return_to(return_to: Option<&str>) -> String {
    match return_to {
        Some(path) if path.starts_with('/') && !path.starts_with("//") && !path.contains('\\') => path.to_string(),
        _ => "/".to_string(),
    }
}

async fn login(State(state): State<SharedState>, Query(query): Query<LoginQuery>) -> Response {
    match state.oidc.begin(&state.pool, &safe_return_to(query.return_to.as_deref())).await {
        Ok(url) => Redirect::to(url.as_str()).into_response(),
        Err(e) => {
            tracing::error!(error = %e, "could not start sign-in");
            metrics::counter!("stormcrow_signins_total", "result" => "provider_unavailable").increment(1);
            (StatusCode::SERVICE_UNAVAILABLE, "Sign-in is unavailable right now. Try again in a minute.")
                .into_response()
        }
    }
}

#[derive(Deserialize)]
struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

async fn callback(State(state): State<SharedState>, Query(query): Query<CallbackQuery>) -> Response {
    let failed = |reason: &'static str| {
        metrics::counter!("stormcrow_signins_total", "result" => reason).increment(1);
        Redirect::to(&format!("/?signin_error={reason}")).into_response()
    };
    if query.error.is_some() {
        return failed("cancelled");
    }
    let (Some(code), Some(login_state)) = (query.code, query.state) else {
        return failed("invalid");
    };
    let identity = match state.oidc.finish(&state.pool, &login_state, &code).await {
        Ok(identity) => identity,
        Err(oidc::SignInError::NotAllowed(reason)) => {
            tracing::warn!(reason, "sign-in refused");
            return failed("not_allowed");
        }
        Err(e) => {
            tracing::warn!(error = %e, "sign-in failed");
            return failed("failed");
        }
    };
    let result = async {
        let user_id =
            upsert_user(&state.pool, &state.config.oidc_issuer_url, &identity.subject, &identity.email, &identity.name)
                .await?;
        create_session(&state.pool, &state.config, user_id).await
    }
    .await;
    match result {
        Ok(token) => {
            metrics::counter!("stormcrow_signins_total", "result" => "ok").increment(1);
            let mut response = Redirect::to(&identity.return_to).into_response();
            response.headers_mut().insert(
                header::SET_COOKIE,
                session_set_cookie(&state.config, &token, state.config.session_max.as_secs()),
            );
            response
        }
        Err(e) => {
            tracing::error!(error = %e, "could not create a session");
            failed("failed")
        }
    }
}

async fn logout(State(state): State<SharedState>, headers: HeaderMap) -> AppResult<Response> {
    if let Some(token) = session_cookie(&headers, cookie_name(&state.config)) {
        sqlx::query("DELETE FROM sessions WHERE token_hash = $1").bind(token_hash(&token)).execute(&state.pool).await?;
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    response.headers_mut().insert(header::SET_COOKIE, session_set_cookie(&state.config, "", 0));
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn return_to_stays_on_this_site() {
        assert_eq!(safe_return_to(Some("/sent")), "/sent");
        assert_eq!(safe_return_to(Some("//evil.example")), "/");
        assert_eq!(safe_return_to(Some("/\\evil.example")), "/");
        assert_eq!(safe_return_to(Some("https://evil.example")), "/");
        assert_eq!(safe_return_to(None), "/");
    }

    #[test]
    fn reads_the_session_cookie() {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_static("a=1; __Host-stormcrow=tok; b=2"));
        assert_eq!(session_cookie(&headers, "__Host-stormcrow").as_deref(), Some("tok"));
        assert_eq!(session_cookie(&headers, "stormcrow"), None);
    }
}
