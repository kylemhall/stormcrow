//! Labelling pasted links, and the Zoho credentials that labelling ticket
//! links and syncing Zoho work need.

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::api::field_defs;
use crate::app::SharedState;
use crate::auth::CurrentUser;
use crate::crypto::Sealed;
use crate::error::{AppError, AppResult, ErrorBody};
use crate::model::{FieldType, FieldValue};
use crate::resolve::{ResolveError, ZohoCredentials, resolve};

#[derive(Deserialize, ToSchema)]
pub struct ResolveRequest {
    field_key: String,
    url: String,
}

#[derive(Serialize, ToSchema)]
pub struct ResolveResult {
    value: FieldValue,
    /// Why the link couldn't be labelled. The value still holds the URL, so
    /// it can be saved anyway.
    error: Option<String>,
}

/// Labels a pasted link using the resolver its field asks for.
#[utoipa::path(post, path = "/resolve", tag = "fields", request_body = ResolveRequest, security(("session" = [])),
    responses((status = 200, body = ResolveResult), (status = 404, body = ErrorBody)))]
pub async fn resolve_link(
    State(state): State<SharedState>,
    user: CurrentUser,
    Json(input): Json<ResolveRequest>,
) -> AppResult<Json<ResolveResult>> {
    let url = input.url.trim();
    let defs = field_defs::load(&state.pool, user.id).await?;
    let def =
        defs.iter().find(|def| def.key == input.field_key && def.kind == FieldType::Link).ok_or(AppError::NotFound)?;
    let credentials = load_zoho(&state, user.id).await?;
    Ok(Json(match resolve(def.resolver.as_ref(), url, &state.zoho, credentials.as_ref()).await {
        Ok(value) => ResolveResult { value, error: None },
        Err(e) => ResolveResult { value: FieldValue::link(url, ""), error: Some(e.to_string()) },
    }))
}

pub async fn load_zoho(state: &SharedState, user_id: Uuid) -> AppResult<Option<ZohoCredentials>> {
    let row: Option<(String, Vec<u8>, Vec<u8>)> =
        sqlx::query_as("SELECT key_id, nonce, ciphertext FROM zoho_credentials WHERE user_id = $1")
            .bind(user_id)
            .fetch_optional(&state.pool)
            .await?;
    let Some((key_id, nonce, ciphertext)) = row else {
        return Ok(None);
    };
    let plaintext = state
        .config
        .secret_box
        .open(&Sealed { key_id, nonce, ciphertext }, user_id.as_bytes())
        .map_err(|e| anyhow::anyhow!("zoho credentials for {user_id}: {e}"))?;
    Ok(Some(serde_json::from_slice(&plaintext).map_err(|e| anyhow::anyhow!("zoho credentials for {user_id}: {e}"))?))
}

#[derive(Serialize, ToSchema)]
pub struct ZohoSettings {
    configured: bool,
    client_id: String,
    accounts_url: String,
    desk_url: String,
    org_id: String,
    projects_url: String,
    portal_id: String,
    /// Whether your open Zoho Desk tickets are synced to your lists.
    desk_sync: bool,
    /// Whether your open Zoho Projects tasks are synced to your lists.
    projects_sync: bool,
    #[serde(with = "time::serde::rfc3339::option")]
    last_synced_at: Option<OffsetDateTime>,
    /// What went wrong in the last sync, if anything.
    last_error: Option<String>,
}

async fn zoho_settings(state: &SharedState, user_id: Uuid) -> AppResult<ZohoSettings> {
    let credentials = load_zoho(state, user_id).await?.unwrap_or_default();
    let sync: Option<(bool, bool, Option<OffsetDateTime>, Option<String>)> = sqlx::query_as(
        "SELECT desk_enabled, projects_enabled, finished_at, last_error FROM zoho_sync WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_optional(&state.pool)
    .await?;
    let (desk_sync, projects_sync, last_synced_at, last_error) = sync.unwrap_or_default();
    let configured = credentials.is_complete();
    let credentials = credentials.with_defaults();
    Ok(ZohoSettings {
        configured,
        client_id: credentials.client_id,
        accounts_url: credentials.accounts_url,
        desk_url: credentials.desk_url,
        org_id: credentials.org_id,
        projects_url: credentials.projects_url,
        portal_id: credentials.portal_id,
        desk_sync,
        projects_sync,
        last_synced_at,
        last_error,
    })
}

/// Your Zoho settings. The client secret and refresh token are never sent
/// back.
#[utoipa::path(get, path = "/settings/zoho", tag = "settings", security(("session" = [])),
    responses((status = 200, body = ZohoSettings)))]
pub async fn get_zoho(State(state): State<SharedState>, user: CurrentUser) -> AppResult<Json<ZohoSettings>> {
    Ok(Json(zoho_settings(&state, user.id).await?))
}

#[derive(Deserialize, ToSchema)]
pub struct ZohoInput {
    client_id: String,
    client_secret: String,
    refresh_token: String,
    #[serde(default)]
    accounts_url: String,
    #[serde(default)]
    desk_url: String,
    #[serde(default)]
    org_id: String,
    #[serde(default)]
    projects_url: String,
    #[serde(default)]
    portal_id: String,
}

/// The server calls these URLs with the user's credentials, so they must be
/// Zoho's own, or anyone could point the server at an internal address.
fn is_zoho_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| {
        url.scheme() == "https"
            && url.port().is_none()
            && url.path() == "/"
            && url.host_str().is_some_and(|host| {
                ["zoho.com", "zoho.eu", "zoho.in", "zoho.com.au", "zoho.jp", "zoho.ca", "zoho.sa", "zohocloud.ca"]
                    .iter()
                    .any(|domain| host.ends_with(&format!(".{domain}")))
            })
    })
}

/// Saves your Zoho credentials, encrypted.
#[utoipa::path(put, path = "/settings/zoho", tag = "settings", request_body = ZohoInput, security(("session" = [])),
    responses((status = 200, body = ZohoSettings), (status = 400, body = ErrorBody)))]
pub async fn put_zoho(
    State(state): State<SharedState>,
    user: CurrentUser,
    Json(input): Json<ZohoInput>,
) -> AppResult<Json<ZohoSettings>> {
    let credentials = ZohoCredentials {
        client_id: input.client_id.trim().into(),
        client_secret: input.client_secret.trim().into(),
        refresh_token: input.refresh_token.trim().into(),
        accounts_url: input.accounts_url.trim().trim_end_matches('/').into(),
        desk_url: input.desk_url.trim().trim_end_matches('/').into(),
        org_id: input.org_id.trim().into(),
        projects_url: input.projects_url.trim().trim_end_matches('/').into(),
        portal_id: input.portal_id.trim().into(),
    }
    .with_defaults();
    if !credentials.is_complete() {
        return Err(AppError::BadRequest("client ID, client secret and refresh token are all required".into()));
    }
    if !credentials.portal_id.chars().all(|c| c.is_ascii_digit()) {
        return Err(AppError::BadRequest("the Projects portal ID is a number".into()));
    }
    for url in [&credentials.accounts_url, &credentials.desk_url, &credentials.projects_url] {
        if !is_zoho_url(&format!("{url}/")) {
            return Err(AppError::BadRequest(format!("{url} is not a Zoho https address")));
        }
    }
    let plaintext = serde_json::to_vec(&credentials).map_err(anyhow::Error::from)?;
    let sealed = state.config.secret_box.seal(&plaintext, user.id.as_bytes());
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "INSERT INTO zoho_credentials (user_id, key_id, nonce, ciphertext) VALUES ($1, $2, $3, $4)
         ON CONFLICT (user_id) DO UPDATE
            SET key_id = EXCLUDED.key_id, nonce = EXCLUDED.nonce, ciphertext = EXCLUDED.ciphertext, updated_at = now()",
    )
    .bind(user.id)
    .bind(&sealed.key_id)
    .bind(&sealed.nonce)
    .bind(&sealed.ciphertext)
    .execute(&mut *tx)
    .await?;
    forget_zoho_accounts(&mut tx, user.id).await?;
    tx.commit().await?;
    Ok(Json(zoho_settings(&state, user.id).await?))
}

/// New credentials may belong to another Zoho account, so the ids the sync
/// learned from the old ones are dropped, and the next sync may run at once.
async fn forget_zoho_accounts(conn: &mut sqlx::PgConnection, user_id: Uuid) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE zoho_sync SET desk_agent_id = NULL, projects_portal_id = NULL, projects_portal_url = NULL,
                projects_zpuid = NULL, started_at = NULL, last_error = NULL
          WHERE user_id = $1",
    )
    .bind(user_id)
    .execute(conn)
    .await?;
    Ok(())
}

/// Removes your Zoho credentials. Tasks already synced stay on your lists.
#[utoipa::path(delete, path = "/settings/zoho", tag = "settings", security(("session" = [])),
    responses((status = 204)))]
pub async fn delete_zoho(State(state): State<SharedState>, user: CurrentUser) -> AppResult<StatusCode> {
    let mut tx = state.pool.begin().await?;
    sqlx::query("DELETE FROM zoho_credentials WHERE user_id = $1").bind(user.id).execute(&mut *tx).await?;
    forget_zoho_accounts(&mut tx, user.id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
pub struct ZohoSyncChoice {
    desk: bool,
    projects: bool,
}

/// Turns syncing your open Zoho Desk tickets and Projects tasks on or off.
#[utoipa::path(put, path = "/settings/zoho/sync", tag = "settings", request_body = ZohoSyncChoice,
    security(("session" = [])), responses((status = 200, body = ZohoSettings)))]
pub async fn put_zoho_sync(
    State(state): State<SharedState>,
    user: CurrentUser,
    Json(input): Json<ZohoSyncChoice>,
) -> AppResult<Json<ZohoSettings>> {
    sqlx::query(
        "INSERT INTO zoho_sync (user_id, desk_enabled, projects_enabled) VALUES ($1, $2, $3)
         ON CONFLICT (user_id) DO UPDATE
            SET desk_enabled = EXCLUDED.desk_enabled, projects_enabled = EXCLUDED.projects_enabled,
                started_at = NULL, last_error = NULL",
    )
    .bind(user.id)
    .bind(input.desk)
    .bind(input.projects)
    .execute(&state.pool)
    .await?;
    Ok(Json(zoho_settings(&state, user.id).await?))
}

#[derive(Serialize, ToSchema)]
pub struct ZohoTest {
    ok: bool,
    error: Option<String>,
}

/// Checks your saved Zoho credentials by fetching a fresh access token.
#[utoipa::path(post, path = "/settings/zoho/test", tag = "settings", security(("session" = [])),
    responses((status = 200, body = ZohoTest)))]
pub async fn test_zoho(State(state): State<SharedState>, user: CurrentUser) -> AppResult<Json<ZohoTest>> {
    let result = match load_zoho(&state, user.id).await? {
        Some(credentials) => state.zoho.test(&credentials).await,
        None => Err(ResolveError::NotConfigured),
    };
    Ok(Json(ZohoTest { ok: result.is_ok(), error: result.err().map(|e| e.to_string()) }))
}

#[derive(Deserialize, IntoParams)]
pub struct SyncQuery {
    /// Sync now unless the last sync was under 30 seconds ago, rather than
    /// waiting out the usual five minutes.
    #[serde(default)]
    force: bool,
}

#[derive(Serialize, ToSchema)]
pub struct ZohoSyncResult {
    /// False when syncing is off or the last sync was too recent.
    ran: bool,
    created: u32,
    updated: u32,
    /// Tasks moved to Done because their Zoho item closed.
    closed: u32,
    #[serde(with = "time::serde::rfc3339::option")]
    last_synced_at: Option<OffsetDateTime>,
    last_error: Option<String>,
}

/// Brings your open Zoho Desk tickets and Projects tasks into your lists, if
/// syncing is on and the last sync is old enough. Clients call this as they
/// refresh, and reload the lists when anything changed.
#[utoipa::path(post, path = "/zoho/sync", tag = "settings", params(SyncQuery), security(("session" = [])),
    responses((status = 200, body = ZohoSyncResult)))]
pub async fn sync_zoho(
    State(state): State<SharedState>,
    user: CurrentUser,
    Query(query): Query<SyncQuery>,
) -> AppResult<Json<ZohoSyncResult>> {
    let outcome = crate::zoho_sync::sync(&state, user.id, &user.email, query.force).await?;
    Ok(Json(ZohoSyncResult {
        ran: outcome.ran,
        created: outcome.counts.created,
        updated: outcome.counts.updated,
        closed: outcome.counts.closed,
        last_synced_at: outcome.finished_at,
        last_error: outcome.error,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_zoho_addresses() {
        assert!(is_zoho_url("https://desk.zoho.com/"));
        assert!(is_zoho_url("https://accounts.zoho.eu/"));
        assert!(!is_zoho_url("http://desk.zoho.com/"));
        assert!(!is_zoho_url("https://desk.zoho.com:8443/"));
        assert!(!is_zoho_url("https://zoho.com.evil.example/"));
        assert!(!is_zoho_url("https://evil.example/"));
        assert!(!is_zoho_url("https://169.254.169.254/"));
        assert!(!is_zoho_url("https://desk.zoho.com.evil.example/"));
    }
}
