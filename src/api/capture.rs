//! Personal capture tokens and the endpoint they unlock. A token can do one
//! thing: add an item to its owner's Inbox. Nothing else accepts a token.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::api::tasks::{NewTaskRow, check_task_limit, clean_body, clean_title, insert_task, lock_user_lists, new_id};
use crate::app::SharedState;
use crate::auth::CurrentUser;
use crate::crypto::{random_token, token_hash};
use crate::error::{AppError, AppResult, ErrorBody};
use crate::model::{Priority, Status};
use crate::ratelimit;

pub const TOKEN_PREFIX: &str = "scw_";
pub const MAX_TOKENS_PER_USER: i64 = 20;
pub const CAPTURES_PER_HOUR: i32 = 60;

#[derive(Serialize, ToSchema)]
pub struct TokenInfo {
    id: Uuid,
    name: String,
    /// The start of the token, to tell tokens apart.
    prefix: String,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    last_used_at: Option<OffsetDateTime>,
}

#[derive(Serialize, ToSchema)]
pub struct CreatedToken {
    #[serde(flatten)]
    info: TokenInfo,
    /// The token itself. It is shown only this once.
    token: String,
}

#[derive(Deserialize, ToSchema)]
pub struct NewToken {
    name: String,
}

/// Your capture tokens.
#[utoipa::path(get, path = "/tokens", tag = "capture", security(("session" = [])),
    responses((status = 200, body = Vec<TokenInfo>), (status = 401, body = ErrorBody)))]
pub async fn list_tokens(State(state): State<SharedState>, user: CurrentUser) -> AppResult<Json<Vec<TokenInfo>>> {
    let rows: Vec<(Uuid, String, String, OffsetDateTime, Option<OffsetDateTime>)> = sqlx::query_as(
        "SELECT id, name, prefix, created_at, last_used_at FROM api_tokens WHERE user_id = $1 ORDER BY created_at",
    )
    .bind(user.id)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(id, name, prefix, created_at, last_used_at)| TokenInfo {
                id,
                name,
                prefix,
                created_at,
                last_used_at,
            })
            .collect(),
    ))
}

/// Creates a capture token for a Siri Shortcut or similar. The response is
/// the only time the token is shown.
#[utoipa::path(post, path = "/tokens", tag = "capture", request_body = NewToken, security(("session" = [])),
    responses((status = 201, body = CreatedToken), (status = 400, body = ErrorBody)))]
pub async fn create_token(
    State(state): State<SharedState>,
    user: CurrentUser,
    Json(input): Json<NewToken>,
) -> AppResult<(StatusCode, Json<CreatedToken>)> {
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(AppError::BadRequest("give the token a name of up to 100 characters".into()));
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM api_tokens WHERE user_id = $1")
        .bind(user.id)
        .fetch_one(&state.pool)
        .await?;
    if count >= MAX_TOKENS_PER_USER {
        return Err(AppError::BadRequest(format!("you already have {MAX_TOKENS_PER_USER} tokens; revoke one first")));
    }
    let token = random_token(TOKEN_PREFIX, 32);
    let prefix: String = token.chars().take(TOKEN_PREFIX.len() + 6).collect();
    let id = Uuid::new_v4();
    let created_at: OffsetDateTime = sqlx::query_scalar(
        "INSERT INTO api_tokens (id, user_id, name, token_hash, prefix) VALUES ($1, $2, $3, $4, $5) RETURNING created_at",
    )
    .bind(id)
    .bind(user.id)
    .bind(name)
    .bind(token_hash(&token))
    .bind(&prefix)
    .fetch_one(&state.pool)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(CreatedToken { info: TokenInfo { id, name: name.into(), prefix, created_at, last_used_at: None }, token }),
    ))
}

/// Revokes one of your capture tokens.
#[utoipa::path(delete, path = "/tokens/{id}", tag = "capture", params(("id" = Uuid, Path)),
    security(("session" = [])), responses((status = 204), (status = 404, body = ErrorBody)))]
pub async fn delete_token(
    State(state): State<SharedState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let deleted = sqlx::query("DELETE FROM api_tokens WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user.id)
        .execute(&state.pool)
        .await?;
    if deleted.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
pub struct Capture {
    /// The first line becomes the title, the rest the body.
    text: String,
    /// A priority key or label, like "today" or "This week". Anything not
    /// understood is treated as "No rush".
    priority: Option<String>,
}

/// Plain text a voice assistant can read back.
fn spoken(status: StatusCode, text: &str) -> Response {
    (status, [(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text.to_string()).into_response()
}

/// Adds an item to the token owner's Inbox. Send JSON, or plain text for
/// just the item. The reply is a short plain-text sentence for Siri to read.
#[utoipa::path(post, path = "/capture", tag = "capture",
    request_body(content(
        (Capture = "application/json"),
        (String = "text/plain")
    )),
    security(("capture_token" = [])),
    responses(
        (status = 201, body = String, content_type = "text/plain", description = "For example \"Added to your Inbox as Today.\""),
        (status = 400, body = String, content_type = "text/plain"),
        (status = 401, body = String, content_type = "text/plain"),
        (status = 429, body = String, content_type = "text/plain")))]
pub async fn capture(State(state): State<SharedState>, headers: HeaderMap, body: Bytes) -> Response {
    match capture_inner(&state, &headers, &body).await {
        Ok(message) => spoken(StatusCode::CREATED, &message),
        Err(AppError::Unauthorized) => spoken(
            StatusCode::UNAUTHORIZED,
            "Stormcrow didn't accept that token. Make a new one in Stormcrow's settings.",
        ),
        Err(AppError::TooManyRequests) => {
            spoken(StatusCode::TOO_MANY_REQUESTS, "That's a lot of captures. Try again later.")
        }
        Err(AppError::BadRequest(message)) => spoken(StatusCode::BAD_REQUEST, &message),
        Err(e) => {
            let response = e.into_response();
            spoken(response.status(), "Stormcrow couldn't save that. Try again in a minute.")
        }
    }
}

async fn capture_inner(state: &SharedState, headers: &HeaderMap, body: &[u8]) -> AppResult<String> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|token| token.starts_with(TOKEN_PREFIX))
        .ok_or(AppError::Unauthorized)?;
    let row: Option<(Uuid, Uuid, OffsetDateTime)> = sqlx::query_as(
        "UPDATE api_tokens t SET last_used_at = now() FROM users u
          WHERE t.token_hash = $1 AND u.id = t.user_id
          RETURNING t.id, t.user_id, u.verified_at",
    )
    .bind(token_hash(token))
    .fetch_optional(&state.pool)
    .await?;
    let (token_id, user_id, verified_at) = row.ok_or(AppError::Unauthorized)?;
    // A token only works while its owner is still allowed to sign in
    crate::auth::ensure_verified(state, user_id, verified_at).await?;

    let is_json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"));
    let input = if is_json {
        serde_json::from_slice::<Capture>(body).map_err(|e| AppError::BadRequest(format!("That wasn't valid: {e}")))?
    } else {
        Capture { text: String::from_utf8_lossy(body).into_owned(), priority: None }
    };
    let text = input.text.trim();
    if text.is_empty() {
        return Err(AppError::BadRequest("There was nothing to add.".into()));
    }
    if !ratelimit::allow(&state.pool, &format!("capture:{token_id}"), CAPTURES_PER_HOUR, 3600).await? {
        return Err(AppError::TooManyRequests);
    }

    let (title, rest) = text.split_once('\n').unwrap_or((text, ""));
    let heard = input.priority.as_deref().map(str::trim).filter(|p| !p.is_empty());
    let priority = heard.and_then(Priority::parse_loose);
    let mut task = NewTaskRow::new(new_id(), clean_title(title)?, Status::Inbox);
    task.body = clean_body(rest)?;
    task.priority = priority.unwrap_or_default();

    let mut tx = state.pool.begin().await?;
    lock_user_lists(&mut tx, user_id).await?;
    insert_task(&mut tx, user_id, task).await?;
    check_task_limit(&mut tx, user_id).await?;
    tx.commit().await?;
    metrics::counter!("stormcrow_tasks_created_total", "source" => "capture").increment(1);

    Ok(match (priority, heard) {
        (Some(Priority::Whenever), _) | (None, None) => "Added to your Inbox.".to_string(),
        (Some(priority), _) => format!("Added to your Inbox as {}.", priority.label()),
        (None, Some(heard)) => {
            format!("Added to your Inbox. I didn't understand the priority \"{heard}\", so it's No rush.")
        }
    })
}
