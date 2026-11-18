//! Sending a task to someone else's Inbox, and the Sent view. The Sent view
//! reads only the submissions table, so it can never show anything the
//! recipient did to the task beyond its list.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, FromRow};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::api::tasks::{
    NewTaskRow, Person, check_task_limit, clean_body, clean_title, insert_task, lock_user_lists, new_id,
};
use crate::app::SharedState;
use crate::auth::CurrentUser;
use crate::error::{AppError, AppResult, ErrorBody};
use crate::model::{Priority, Status};
use crate::ratelimit;

pub const SUBMISSIONS_PER_HOUR: i32 = 30;

/// Everyone who has signed in, except you.
#[utoipa::path(get, path = "/people", tag = "submissions", security(("session" = [])),
    responses((status = 200, body = Vec<Person>), (status = 401, body = ErrorBody)))]
pub async fn list_people(State(state): State<SharedState>, user: CurrentUser) -> AppResult<Json<Vec<Person>>> {
    let people: Vec<(Uuid, String, String)> =
        sqlx::query_as("SELECT id, name, email FROM users WHERE id <> $1 ORDER BY lower(name), email")
            .bind(user.id)
            .fetch_all(&state.pool)
            .await?;
    Ok(Json(people.into_iter().map(|(id, name, email)| Person { id, name, email }).collect()))
}

#[derive(Deserialize, ToSchema)]
pub struct NewSubmission {
    recipient_id: Uuid,
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    priority: Priority,
}

/// One thing you sent, as you sent it, and where it is now.
#[derive(Serialize, ToSchema, FromRow)]
pub struct SentItem {
    id: Uuid,
    #[sqlx(flatten)]
    recipient: Recipient,
    title: String,
    body: String,
    /// The priority you chose. The recipient may since have changed it.
    priority: Priority,
    /// The list it is on now.
    status: Status,
    #[serde(with = "time::serde::rfc3339")]
    status_changed_at: OffsetDateTime,
    /// Set when the recipient deleted it.
    #[serde(with = "time::serde::rfc3339::option")]
    removed_at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct Recipient {
    #[sqlx(rename = "recipient_id")]
    id: Uuid,
    #[sqlx(rename = "recipient_name")]
    name: String,
}

const SENT_SELECT: &str = "
    SELECT s.id, s.recipient_id, u.name AS recipient_name, s.title, s.body, s.priority, s.status,
           s.status_changed_at, s.removed_at, s.created_at
      FROM submissions s JOIN users u ON u.id = s.recipient_id";

/// Puts a task in someone else's Inbox with the priority you choose.
#[utoipa::path(post, path = "/submissions", tag = "submissions", request_body = NewSubmission,
    security(("session" = [])),
    responses((status = 201, body = SentItem), (status = 400, body = ErrorBody), (status = 404, body = ErrorBody),
              (status = 429, body = ErrorBody)))]
pub async fn create_submission(
    State(state): State<SharedState>,
    user: CurrentUser,
    Json(input): Json<NewSubmission>,
) -> AppResult<(StatusCode, Json<SentItem>)> {
    if input.recipient_id == user.id {
        return Err(AppError::BadRequest("to add to your own list, create a task instead".into()));
    }
    let title = clean_title(&input.title)?;
    let body = clean_body(&input.body)?;
    if !ratelimit::allow(&state.pool, &format!("submission:{}", user.id), SUBMISSIONS_PER_HOUR, 3600).await? {
        return Err(AppError::TooManyRequests);
    }

    let mut tx = state.pool.begin().await?;
    let recipient_exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users WHERE id = $1)")
        .bind(input.recipient_id)
        .fetch_one(&mut *tx)
        .await?;
    if !recipient_exists {
        return Err(AppError::NotFound);
    }
    let submission_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO submissions (id, submitter_id, recipient_id, title, body, priority) VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(submission_id)
    .bind(user.id)
    .bind(input.recipient_id)
    .bind(&title)
    .bind(&body)
    .bind(input.priority)
    .execute(&mut *tx)
    .await?;

    lock_user_lists(&mut tx, input.recipient_id).await?;
    let mut task = NewTaskRow::new(new_id(), title, Status::Inbox);
    task.body = body;
    task.priority = input.priority;
    task.submission_id = Some(submission_id);
    insert_task(&mut tx, input.recipient_id, task).await?;
    check_task_limit(&mut tx, input.recipient_id).await?;

    let item: SentItem = sqlx::query_as(AssertSqlSafe(format!("{SENT_SELECT} WHERE s.id = $1")))
        .bind(submission_id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    metrics::counter!("stormcrow_submissions_sent_total").increment(1);
    metrics::counter!("stormcrow_tasks_created_total", "source" => "submission").increment(1);
    Ok((StatusCode::CREATED, Json(item)))
}

/// Everything you have sent to other people, newest first.
#[utoipa::path(get, path = "/submissions/sent", tag = "submissions", security(("session" = [])),
    responses((status = 200, body = Vec<SentItem>), (status = 401, body = ErrorBody)))]
pub async fn list_sent(State(state): State<SharedState>, user: CurrentUser) -> AppResult<Json<Vec<SentItem>>> {
    let items: Vec<SentItem> =
        sqlx::query_as(AssertSqlSafe(format!("{SENT_SELECT} WHERE s.submitter_id = $1 ORDER BY s.created_at DESC")))
            .bind(user.id)
            .fetch_all(&state.pool)
            .await?;
    Ok(Json(items))
}
