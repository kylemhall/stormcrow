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
use crate::crypto::{Sealed, random_token, token_hash};
use crate::error::{AppError, AppResult};

/// How long someone stays signed in while the identity provider can't be
/// reached for a re-check. After that they are turned away until it can.
const RECHECK_GRACE: time::Duration = time::Duration::hours(24);

/// The header every state-changing request with a session cookie must send.
/// A page on another site can't add a custom header without a CORS
/// preflight, which this server never approves, so this stops CSRF.
pub const CSRF_HEADER: &str = "x-stormcrow";

pub fn cookie_name(config: &Config) -> &'static str {
    if config.secure_cookies() { "__Host-stormcrow" } else { "stormcrow" }
}

/// The cookie that ties a sign-in in progress to the browser that began it.
fn login_cookie_name(config: &Config) -> &'static str {
    if config.secure_cookies() { "__Host-stormcrow-login" } else { "stormcrow-login" }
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
        let row: Option<(Uuid, String, String, OffsetDateTime, OffsetDateTime)> = sqlx::query_as(
            "SELECT u.id, u.name, u.email, s.last_used_at, u.verified_at
               FROM sessions s JOIN users u ON u.id = s.user_id
              WHERE s.token_hash = $1 AND s.expires_at > now() AND s.last_used_at > now() - make_interval(secs => $2)",
        )
        .bind(token_hash(&token))
        .bind(state.config.session_idle.as_secs_f64())
        .fetch_optional(&state.pool)
        .await?;
        let (id, name, email, last_used_at, verified_at) = row.ok_or(AppError::Unauthorized)?;
        ensure_verified(state, id, verified_at).await?;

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

/// Makes sure the identity provider still vouches for someone, asking it
/// again once the last answer is older than the re-check interval. This is
/// what ends access for a person whose account was suspended or removed,
/// for their sessions and their capture tokens alike.
pub async fn ensure_verified(state: &SharedState, user_id: Uuid, verified_at: OffsetDateTime) -> AppResult<()> {
    let overdue = OffsetDateTime::now_utc() - verified_at - state.config.session_recheck;
    if overdue <= time::Duration::ZERO {
        return Ok(());
    }
    let within_grace = || if overdue <= RECHECK_GRACE { Ok(()) } else { Err(AppError::Unauthorized) };

    // One request at a time asks the provider; the others carry on meanwhile
    type Claimed = (String, Option<String>, Option<Vec<u8>>, Option<Vec<u8>>);
    let claimed: Option<Claimed> = sqlx::query_as(
        "UPDATE users SET recheck_started_at = now()
          WHERE id = $1 AND (recheck_started_at IS NULL OR recheck_started_at < now() - interval '1 minute')
          RETURNING subject, refresh_key_id, refresh_nonce, refresh_ciphertext",
    )
    .bind(user_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some((subject, key_id, nonce, ciphertext)) = claimed else {
        return within_grace();
    };
    let refresh_token = match (key_id, nonce, ciphertext) {
        (Some(key_id), Some(nonce), Some(ciphertext)) => state
            .config
            .secret_box
            .open(&Sealed { key_id, nonce, ciphertext }, &refresh_token_aad(user_id))
            .ok()
            .and_then(|plaintext| String::from_utf8(plaintext).ok()),
        _ => None,
    };
    let Some(refresh_token) = refresh_token else {
        return end_access(state, user_id, "there is no refresh token to re-check with").await;
    };

    match state.oidc.recheck(&refresh_token).await {
        Ok(rechecked) => {
            let profile = rechecked.profile.as_ref();
            if profile.is_some_and(|profile| profile.subject != subject) {
                return end_access(state, user_id, "the provider answered for a different account").await;
            }
            sqlx::query(
                "UPDATE users SET verified_at = now(), recheck_started_at = NULL,
                        email = coalesce($2, email), name = coalesce($3, name)
                  WHERE id = $1",
            )
            .bind(user_id)
            .bind(profile.map(|profile| &profile.email))
            .bind(profile.map(|profile| &profile.name))
            .execute(&state.pool)
            .await?;
            if let Some(token) = &rechecked.refresh_token {
                store_refresh_token(&state.pool, &state.config, user_id, token).await?;
            }
            metrics::counter!("stormcrow_rechecks_total", "result" => "ok").increment(1);
            Ok(())
        }
        Err(oidc::RecheckError::Refused(reason)) => end_access(state, user_id, &reason).await,
        Err(oidc::RecheckError::Unavailable(reason)) => {
            tracing::warn!(user = %user_id, reason, "could not re-check with the identity provider");
            metrics::counter!("stormcrow_rechecks_total", "result" => "unavailable").increment(1);
            within_grace()
        }
    }
}

/// Signs someone out everywhere and stops their capture tokens, until they
/// sign in again.
async fn end_access(state: &SharedState, user_id: Uuid, reason: &str) -> AppResult<()> {
    tracing::warn!(user = %user_id, reason, "re-check failed, ending access");
    metrics::counter!("stormcrow_rechecks_total", "result" => "refused").increment(1);
    let mut tx = state.pool.begin().await?;
    sqlx::query("DELETE FROM sessions WHERE user_id = $1").bind(user_id).execute(&mut *tx).await?;
    sqlx::query(
        "UPDATE users SET verified_at = 'epoch', refresh_key_id = NULL, refresh_nonce = NULL, refresh_ciphertext = NULL
          WHERE id = $1",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Err(AppError::Unauthorized)
}

// Binds the ciphertext to its owner and its purpose
fn refresh_token_aad(user_id: Uuid) -> Vec<u8> {
    [b"refresh:".as_slice(), user_id.as_bytes()].concat()
}

/// Keeps someone's refresh token, encrypted, for the next re-check.
pub async fn store_refresh_token(pool: &PgPool, config: &Config, user_id: Uuid, token: &str) -> sqlx::Result<()> {
    let sealed = config.secret_box.seal(token.as_bytes(), &refresh_token_aad(user_id));
    sqlx::query("UPDATE users SET refresh_key_id = $2, refresh_nonce = $3, refresh_ciphertext = $4 WHERE id = $1")
        .bind(user_id)
        .bind(&sealed.key_id)
        .bind(&sealed.nonce)
        .bind(&sealed.ciphertext)
        .execute(pool)
        .await?;
    Ok(())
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
         ON CONFLICT (issuer, subject) DO UPDATE
            SET email = EXCLUDED.email, name = EXCLUDED.name, last_seen_at = now(), verified_at = now()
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

fn set_cookie(config: &Config, name: &str, token: &str, max_age: u64) -> HeaderValue {
    let secure = if config.secure_cookies() { "; Secure" } else { "" };
    HeaderValue::from_str(&format!("{name}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}"))
        .expect("cookie values are base64 and always valid header text")
}

fn session_set_cookie(config: &Config, token: &str, max_age: u64) -> HeaderValue {
    set_cookie(config, cookie_name(config), token, max_age)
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
    /// Set when a first attempt came back without a refresh token.
    #[serde(default)]
    consent: bool,
}

/// Only same-site paths are allowed, so the sign-in flow can't be used to
/// send someone to another site. Browsers drop tabs and newlines from a URL
/// and read a backslash as a slash, so "/\t/host" would otherwise become
/// "//host", another site.
fn safe_return_to(return_to: Option<&str>) -> String {
    match return_to {
        Some(path)
            if path.starts_with('/')
                && !path.starts_with("//")
                && !path.contains('\\')
                && !path.chars().any(char::is_control) =>
        {
            path.to_string()
        }
        _ => "/".to_string(),
    }
}

const LOGIN_COOKIE_SECONDS: u64 = 600;

async fn login(State(state): State<SharedState>, Query(query): Query<LoginQuery>) -> Response {
    // Only this browser gets the secret, so only it can finish this sign-in
    let browser = random_token("", 32);
    let return_to = safe_return_to(query.return_to.as_deref());
    match state.oidc.begin(&state.pool, &return_to, &token_hash(&browser), query.consent).await {
        Ok(url) => {
            let mut response = Redirect::to(url.as_str()).into_response();
            response.headers_mut().insert(
                header::SET_COOKIE,
                set_cookie(&state.config, login_cookie_name(&state.config), &browser, LOGIN_COOKIE_SECONDS),
            );
            response
        }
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

async fn callback(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Query(query): Query<CallbackQuery>,
) -> Response {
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
    let Some(browser) = session_cookie(&headers, login_cookie_name(&state.config)) else {
        tracing::warn!("sign-in callback from a browser that didn't begin it");
        return failed("failed");
    };
    let identity = match state.oidc.finish(&state.pool, &login_state, &code, &token_hash(&browser)).await {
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
        let can_recheck = match &identity.refresh_token {
            Some(token) => {
                store_refresh_token(&state.pool, &state.config, user_id, token).await?;
                true
            }
            None => {
                sqlx::query_scalar("SELECT refresh_ciphertext IS NOT NULL FROM users WHERE id = $1")
                    .bind(user_id)
                    .fetch_one(&state.pool)
                    .await?
            }
        };
        if !can_recheck && !identity.consent {
            return Ok(None);
        }
        if !can_recheck {
            tracing::warn!(user = %user_id, "the provider sent no refresh token; this sign-in lasts until the next re-check");
        }
        create_session(&state.pool, &state.config, user_id).await.map(Some)
    }
    .await;
    match result {
        Ok(Some(token)) => {
            metrics::counter!("stormcrow_signins_total", "result" => "ok").increment(1);
            let mut response = Redirect::to(&identity.return_to).into_response();
            let headers = response.headers_mut();
            headers.append(
                header::SET_COOKIE,
                session_set_cookie(&state.config, &token, state.config.session_max.as_secs()),
            );
            headers.append(header::SET_COOKIE, set_cookie(&state.config, login_cookie_name(&state.config), "", 0));
            response
        }
        Ok(None) => {
            // Go round once more, this time asking the provider for consent, which makes it send a refresh token
            let return_to: String = url::form_urlencoded::byte_serialize(identity.return_to.as_bytes()).collect();
            Redirect::to(&format!("/auth/login?consent=true&return_to={return_to}")).into_response()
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
        assert_eq!(safe_return_to(Some("/\t/evil.example")), "/", "browsers drop the tab, leaving //evil.example");
        assert_eq!(safe_return_to(Some("/\n/evil.example")), "/");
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
