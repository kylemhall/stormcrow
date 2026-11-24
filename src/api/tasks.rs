//! A user's own tasks. Every query is scoped by the signed-in user's id.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::AssertSqlSafe;
use sqlx::types::Json as SqlJson;
use sqlx::{FromRow, PgConnection};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::SharedState;
use crate::auth::CurrentUser;
use crate::error::{AppError, AppResult, ErrorBody, StaleBody};
use crate::model::{FieldMap, Priority, Status};
use crate::order::{STEP, between};
use crate::taskfile::{check_links, compact_fields, normalize_body};

pub const MAX_TITLE_CHARS: usize = 500;
pub const MAX_BODY_CHARS: usize = 100_000;
pub const MAX_TASKS_PER_USER: i64 = 20_000;

#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Person {
    pub id: Uuid,
    pub name: String,
    pub email: String,
}

#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub body: String,
    pub status: Status,
    pub priority: Priority,
    #[serde(with = "time::serde::rfc3339")]
    pub priority_set_at: OffsetDateTime,
    /// Manual order within the list, after priority.
    pub order: i64,
    /// Goes up with every change to the content or list. Send it back in
    /// If-Match when changing the task.
    pub version: i64,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
    #[schema(value_type = std::collections::BTreeMap<String, Vec<crate::model::FieldValue>>)]
    pub fields: FieldMap,
    /// Front-matter keys from imported files that the app doesn't use, kept
    /// so an export gives them back.
    #[schema(value_type = Object)]
    pub extra: Map<String, Value>,
    /// Who put this task on the list, when someone else did.
    pub submitted_by: Option<Person>,
    #[serde(with = "time::serde::rfc3339::option")]
    pub submitted_at: Option<OffsetDateTime>,
}

#[derive(FromRow)]
pub struct TaskRow {
    id: String,
    title: String,
    body: String,
    status: Status,
    priority: Priority,
    priority_set_at: OffsetDateTime,
    sort_order: i64,
    version: i64,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    fields: SqlJson<FieldMap>,
    extra: SqlJson<Map<String, Value>>,
    submitter_id: Option<Uuid>,
    submitter_name: Option<String>,
    submitter_email: Option<String>,
    submitted_at: Option<OffsetDateTime>,
}

impl From<TaskRow> for Task {
    fn from(row: TaskRow) -> Self {
        let submitted_by = match (row.submitter_id, row.submitter_name, row.submitter_email) {
            (Some(id), Some(name), Some(email)) => Some(Person { id, name, email }),
            _ => None,
        };
        Task {
            id: row.id,
            title: row.title,
            body: row.body,
            status: row.status,
            priority: row.priority,
            priority_set_at: row.priority_set_at,
            order: row.sort_order,
            version: row.version,
            created_at: row.created_at,
            updated_at: row.updated_at,
            fields: row.fields.0,
            extra: row.extra.0,
            submitted_by,
            submitted_at: row.submitted_at,
        }
    }
}

pub const TASK_SELECT: &str = "
    SELECT t.id, t.title, t.body, t.status, t.priority, t.priority_set_at, t.sort_order, t.version,
           t.created_at, t.updated_at, t.fields, t.extra,
           u.id AS submitter_id, u.name AS submitter_name, u.email AS submitter_email, s.created_at AS submitted_at
      FROM tasks t
      LEFT JOIN submissions s ON s.id = t.submission_id
      LEFT JOIN users u ON u.id = s.submitter_id";

pub const TASK_ORDER: &str = "ORDER BY t.priority DESC, t.sort_order, t.created_at, t.id";

pub async fn fetch_task(conn: &mut PgConnection, user_id: Uuid, id: &str) -> sqlx::Result<Option<Task>> {
    let row: Option<TaskRow> =
        sqlx::query_as(AssertSqlSafe(format!("{TASK_SELECT} WHERE t.user_id = $1 AND t.id = $2")))
            .bind(user_id)
            .bind(id)
            .fetch_optional(conn)
            .await?;
    Ok(row.map(Task::from))
}

/// Serializes order changes for one user, so two replicas can't hand out
/// the same position or renumber a list at the same time.
pub async fn lock_user_lists(conn: &mut PgConnection, user_id: Uuid) -> sqlx::Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 0))").bind(user_id).execute(conn).await?;
    Ok(())
}

pub fn clean_title(title: &str) -> AppResult<String> {
    let title = title.trim();
    if title.chars().count() > MAX_TITLE_CHARS {
        return Err(AppError::BadRequest(format!("title is longer than {MAX_TITLE_CHARS} characters")));
    }
    Ok(if title.is_empty() { "Untitled".into() } else { title.to_string() })
}

pub fn clean_body(body: &str) -> AppResult<String> {
    if body.chars().count() > MAX_BODY_CHARS {
        return Err(AppError::BadRequest(format!("body is longer than {MAX_BODY_CHARS} characters")));
    }
    Ok(normalize_body(body))
}

/// Everything needed to put a new task on a list.
pub struct NewTaskRow {
    pub id: String,
    pub title: String,
    pub body: String,
    pub status: Status,
    pub priority: Priority,
    pub priority_set_at: Option<OffsetDateTime>,
    pub fields: FieldMap,
    pub extra: Map<String, Value>,
    pub submission_id: Option<Uuid>,
    pub created_at: Option<OffsetDateTime>,
    pub updated_at: Option<OffsetDateTime>,
    /// None puts the task at the top of its list.
    pub sort_order: Option<i64>,
}

impl NewTaskRow {
    pub fn new(id: String, title: String, status: Status) -> Self {
        NewTaskRow {
            id,
            title,
            body: String::new(),
            status,
            priority: Priority::default(),
            priority_set_at: None,
            fields: FieldMap::new(),
            extra: Map::new(),
            submission_id: None,
            created_at: None,
            updated_at: None,
            sort_order: None,
        }
    }
}

/// Inserts a task. Returns false, changing nothing, if the user already has a
/// task with that id. The caller must hold lock_user_lists.
pub async fn insert_task(conn: &mut PgConnection, user_id: Uuid, task: NewTaskRow) -> sqlx::Result<bool> {
    let sort_order = match task.sort_order {
        Some(order) => order,
        None => top_of_list(&mut *conn, user_id, task.status).await?,
    };
    let inserted = sqlx::query(
        "INSERT INTO tasks (user_id, id, title, body, status, priority, priority_set_at, sort_order, fields, extra,
                            submission_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, coalesce($7, now()), $8, $9, $10, $11, coalesce($12, now()), coalesce($13, now()))
         ON CONFLICT (user_id, id) DO NOTHING",
    )
    .bind(user_id)
    .bind(&task.id)
    .bind(&task.title)
    .bind(&task.body)
    .bind(task.status)
    .bind(task.priority)
    .bind(task.priority_set_at)
    .bind(sort_order)
    .bind(SqlJson(&task.fields))
    .bind(SqlJson(&task.extra))
    .bind(task.submission_id)
    .bind(task.created_at)
    .bind(task.updated_at)
    .execute(conn)
    .await?;
    Ok(inserted.rows_affected() == 1)
}

/// The order that puts a task above everything else on a list. The caller
/// must hold lock_user_lists.
pub async fn top_of_list(conn: &mut PgConnection, user_id: Uuid, status: Status) -> sqlx::Result<i64> {
    let top: Option<i64> = sqlx::query_scalar("SELECT min(sort_order) FROM tasks WHERE user_id = $1 AND status = $2")
        .bind(user_id)
        .bind(status)
        .fetch_one(conn)
        .await?;
    Ok(top.map_or(STEP, |top| top.saturating_sub(STEP)))
}

/// Call after adding tasks, inside the same transaction: an error here rolls
/// the additions back when they took someone past the limit.
pub async fn check_task_limit(conn: &mut PgConnection, user_id: Uuid) -> AppResult<()> {
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM tasks WHERE user_id = $1").bind(user_id).fetch_one(conn).await?;
    if count > MAX_TASKS_PER_USER {
        return Err(AppError::BadRequest(format!("a list can't hold more than {MAX_TASKS_PER_USER} tasks in all")));
    }
    Ok(())
}

pub fn new_id() -> String {
    ulid::Ulid::generate().to_string()
}

pub fn is_ulid(id: &str) -> bool {
    id.len() == 26 && ulid::Ulid::from_string(id).is_ok()
}

fn with_etag(task: Task, status: StatusCode) -> Response {
    let etag = format!("\"{}\"", task.version);
    (status, [(header::ETAG, etag)], Json(task)).into_response()
}

/// Reads the version a write is based on from If-Match.
fn if_match(headers: &HeaderMap) -> AppResult<i64> {
    let value = headers
        .get(header::IF_MATCH)
        .ok_or_else(|| AppError::PreconditionRequired("send the task's version in If-Match".into()))?;
    value
        .to_str()
        .ok()
        .map(|v| v.trim().trim_start_matches("W/").trim_matches('"'))
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| AppError::BadRequest("If-Match must be the task's version number".into()))
}

#[derive(Deserialize, IntoParams)]
pub struct ListQuery {
    /// Only this list. Leave out for every list.
    status: Option<Status>,
}

/// Lists your tasks, most urgent first, then in your manual order.
#[utoipa::path(get, path = "/tasks", tag = "tasks", params(ListQuery), security(("session" = [])),
    responses((status = 200, body = Vec<Task>), (status = 401, body = ErrorBody)))]
pub async fn list_tasks(
    State(state): State<SharedState>,
    user: CurrentUser,
    Query(query): Query<ListQuery>,
) -> AppResult<Json<Vec<Task>>> {
    let rows: Vec<TaskRow> = sqlx::query_as(AssertSqlSafe(format!(
        "{TASK_SELECT} WHERE t.user_id = $1 AND ($2::task_status IS NULL OR t.status = $2) {TASK_ORDER}"
    )))
    .bind(user.id)
    .bind(query.status)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows.into_iter().map(Task::from).collect()))
}

#[derive(Deserialize, ToSchema)]
pub struct NewTask {
    /// A ULID made by the client, so retrying a create after a lost
    /// response can't make a duplicate. Made by the server when left out.
    id: Option<String>,
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    status: Option<Status>,
    #[serde(default)]
    priority: Option<Priority>,
    #[serde(default)]
    #[schema(value_type = Option<std::collections::BTreeMap<String, Vec<crate::model::FieldValue>>>)]
    fields: Option<FieldMap>,
}

/// Adds a task to the top of a list. Sending an id that already exists
/// returns that task unchanged, with 200 instead of 201.
#[utoipa::path(post, path = "/tasks", tag = "tasks", request_body = NewTask, security(("session" = [])),
    responses((status = 201, body = Task), (status = 200, body = Task), (status = 400, body = ErrorBody),
              (status = 409, body = ErrorBody)))]
pub async fn create_task(
    State(state): State<SharedState>,
    user: CurrentUser,
    Json(input): Json<NewTask>,
) -> AppResult<Response> {
    let id = match input.id {
        Some(id) if is_ulid(&id) => id,
        Some(_) => return Err(AppError::BadRequest("id must be a ULID".into())),
        None => new_id(),
    };
    let mut task = NewTaskRow::new(id.clone(), clean_title(&input.title)?, input.status.unwrap_or(Status::Inbox));
    task.body = clean_body(&input.body)?;
    task.priority = input.priority.unwrap_or_default();
    task.fields = compact_fields(&input.fields.unwrap_or_default());
    check_links(&task.fields).map_err(AppError::BadRequest)?;

    let mut tx = state.pool.begin().await?;
    lock_user_lists(&mut tx, user.id).await?;
    let created = insert_task(&mut tx, user.id, task).await?;
    if created {
        check_task_limit(&mut tx, user.id).await?;
    }
    let task = fetch_task(&mut tx, user.id, &id).await?.ok_or(AppError::NotFound)?;
    tx.commit().await?;
    if created {
        metrics::counter!("stormcrow_tasks_created_total", "source" => "app").increment(1);
    }
    Ok(with_etag(task, if created { StatusCode::CREATED } else { StatusCode::OK }))
}

/// One of your tasks.
#[utoipa::path(get, path = "/tasks/{id}", tag = "tasks", params(("id" = String, Path)), security(("session" = [])),
    responses((status = 200, body = Task), (status = 404, body = ErrorBody)))]
pub async fn get_task(
    State(state): State<SharedState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> AppResult<Response> {
    let mut conn = state.pool.acquire().await?;
    let task = fetch_task(&mut conn, user.id, &id).await?.ok_or(AppError::NotFound)?;
    Ok(with_etag(task, StatusCode::OK))
}

#[derive(Deserialize, ToSchema)]
pub struct TaskPatch {
    title: Option<String>,
    body: Option<String>,
    priority: Option<Priority>,
    #[schema(value_type = Option<std::collections::BTreeMap<String, Vec<crate::model::FieldValue>>>)]
    fields: Option<FieldMap>,
    #[schema(value_type = Option<Object>)]
    extra: Option<Map<String, Value>>,
}

/// Changes a task's content. Send the version you last saw in If-Match; if
/// the task has changed since, nothing is written and the response is 412
/// with the task as it is now.
#[utoipa::path(patch, path = "/tasks/{id}", tag = "tasks", request_body = TaskPatch,
    params(("id" = String, Path), ("If-Match" = String, Header, description = "The version this change is based on")),
    security(("session" = [])),
    responses((status = 200, body = Task), (status = 404, body = ErrorBody), (status = 412, body = StaleBody),
              (status = 428, body = ErrorBody)))]
pub async fn update_task(
    State(state): State<SharedState>,
    user: CurrentUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(patch): Json<TaskPatch>,
) -> AppResult<Response> {
    let base_version = if_match(&headers)?;
    let title = patch.title.as_deref().map(clean_title).transpose()?;
    let body = patch.body.as_deref().map(clean_body).transpose()?;
    let fields = patch.fields.as_ref().map(compact_fields);
    if let Some(fields) = &fields {
        check_links(fields).map_err(AppError::BadRequest)?;
    }

    let mut tx = state.pool.begin().await?;
    let current: Option<(i64, Priority)> =
        sqlx::query_as("SELECT version, priority FROM tasks WHERE user_id = $1 AND id = $2 FOR UPDATE")
            .bind(user.id)
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?;
    let (version, priority) = current.ok_or(AppError::NotFound)?;
    if version != base_version {
        let current = fetch_task(&mut tx, user.id, &id).await?.ok_or(AppError::NotFound)?;
        return Err(AppError::Stale(Box::new(current)));
    }
    let priority_changed = patch.priority.is_some_and(|new| new != priority);
    sqlx::query(
        "UPDATE tasks SET title = coalesce($3, title), body = coalesce($4, body), priority = coalesce($5, priority),
                priority_set_at = CASE WHEN $6 THEN now() ELSE priority_set_at END,
                fields = coalesce($7, fields), extra = coalesce($8, extra),
                version = version + 1, updated_at = now()
          WHERE user_id = $1 AND id = $2",
    )
    .bind(user.id)
    .bind(&id)
    .bind(title)
    .bind(body)
    .bind(patch.priority)
    .bind(priority_changed)
    .bind(fields.map(SqlJson))
    .bind(patch.extra.map(SqlJson))
    .execute(&mut *tx)
    .await?;
    let task = fetch_task(&mut tx, user.id, &id).await?.ok_or(AppError::NotFound)?;
    tx.commit().await?;
    Ok(with_etag(task, StatusCode::OK))
}

/// Deletes a task. Send the version you last saw in If-Match, so a task
/// changed elsewhere isn't deleted unseen.
#[utoipa::path(delete, path = "/tasks/{id}", tag = "tasks",
    params(("id" = String, Path), ("If-Match" = String, Header, description = "The version you last saw")),
    security(("session" = [])),
    responses((status = 204), (status = 404, body = ErrorBody), (status = 412, body = StaleBody)))]
pub async fn delete_task(
    State(state): State<SharedState>,
    user: CurrentUser,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> AppResult<StatusCode> {
    let base_version = if_match(&headers)?;
    let mut tx = state.pool.begin().await?;
    let deleted = sqlx::query("DELETE FROM tasks WHERE user_id = $1 AND id = $2 AND version = $3")
        .bind(user.id)
        .bind(&id)
        .bind(base_version)
        .execute(&mut *tx)
        .await?;
    if deleted.rows_affected() == 0 {
        let current = fetch_task(&mut tx, user.id, &id).await?.ok_or(AppError::NotFound)?;
        return Err(AppError::Stale(Box::new(current)));
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
pub struct MoveTask {
    status: Status,
    /// The task that should end up just above this one.
    after_id: Option<String>,
    /// The task that should end up just below this one.
    before_id: Option<String>,
}

/// Moves a task to a list and position. With neither neighbor given, it goes
/// to the top of the list, as a newly captured task does. Moving doesn't need
/// If-Match, since it never overwrites content; changing lists still raises
/// the version.
#[utoipa::path(post, path = "/tasks/{id}/move", tag = "tasks", request_body = MoveTask,
    params(("id" = String, Path)), security(("session" = [])),
    responses((status = 200, body = Task), (status = 404, body = ErrorBody)))]
pub async fn move_task(
    State(state): State<SharedState>,
    user: CurrentUser,
    Path(id): Path<String>,
    Json(input): Json<MoveTask>,
) -> AppResult<Response> {
    let mut tx = state.pool.begin().await?;
    lock_user_lists(&mut tx, user.id).await?;
    let exists: Option<Status> =
        sqlx::query_scalar("SELECT status FROM tasks WHERE user_id = $1 AND id = $2 FOR UPDATE")
            .bind(user.id)
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?;
    let old_status = exists.ok_or(AppError::NotFound)?;

    let mut prev = neighbor_order(&mut tx, user.id, input.status, &id, input.after_id.as_deref()).await?;
    let mut next = neighbor_order(&mut tx, user.id, input.status, &id, input.before_id.as_deref()).await?;
    if prev.is_none() && next.is_none() {
        next = sqlx::query_scalar("SELECT min(sort_order) FROM tasks WHERE user_id = $1 AND status = $2 AND id <> $3")
            .bind(user.id)
            .bind(input.status)
            .bind(&id)
            .fetch_one(&mut *tx)
            .await?;
    }
    let order = match between(prev, next) {
        Some(order) => order,
        None => {
            renumber(&mut tx, user.id, input.status, &id).await?;
            prev = neighbor_order(&mut tx, user.id, input.status, &id, input.after_id.as_deref()).await?;
            next = neighbor_order(&mut tx, user.id, input.status, &id, input.before_id.as_deref()).await?;
            between(prev, next).ok_or_else(|| anyhow::anyhow!("no room between neighbors after renumbering"))?
        }
    };
    sqlx::query(
        "UPDATE tasks SET status = $3, sort_order = $4,
                version = version + CASE WHEN status = $3 THEN 0 ELSE 1 END,
                updated_at = CASE WHEN status = $3 THEN updated_at ELSE now() END
          WHERE user_id = $1 AND id = $2",
    )
    .bind(user.id)
    .bind(&id)
    .bind(input.status)
    .bind(order)
    .execute(&mut *tx)
    .await?;
    let task = fetch_task(&mut tx, user.id, &id).await?.ok_or(AppError::NotFound)?;
    tx.commit().await?;
    if old_status != input.status {
        tracing::debug!(task = %id, from = old_status.as_str(), to = input.status.as_str(), "task moved");
    }
    Ok(with_etag(task, StatusCode::OK))
}

/// The order of a neighbor in the target list. A neighbor that isn't there
/// (deleted, moved, or another user's) is ignored rather than an error, since
/// the client's view of the list may be a little behind.
async fn neighbor_order(
    conn: &mut PgConnection,
    user_id: Uuid,
    status: Status,
    moving: &str,
    neighbor: Option<&str>,
) -> sqlx::Result<Option<i64>> {
    let Some(neighbor) = neighbor.filter(|neighbor| *neighbor != moving) else {
        return Ok(None);
    };
    sqlx::query_scalar("SELECT sort_order FROM tasks WHERE user_id = $1 AND id = $2 AND status = $3")
        .bind(user_id)
        .bind(neighbor)
        .bind(status)
        .fetch_optional(conn)
        .await
}

/// Spreads a list out to multiples of STEP in its current display order, to
/// make room between neighbors.
async fn renumber(conn: &mut PgConnection, user_id: Uuid, status: Status, except: &str) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE tasks t SET sort_order = n.rn * $4
           FROM (SELECT id, row_number() OVER (ORDER BY priority DESC, sort_order, created_at, id) AS rn
                   FROM tasks WHERE user_id = $1 AND status = $2 AND id <> $3) n
          WHERE t.user_id = $1 AND t.id = n.id",
    )
    .bind(user_id)
    .bind(status)
    .bind(except)
    .bind(STEP)
    .execute(conn)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn if_match_forms() {
        let mut headers = HeaderMap::new();
        assert!(matches!(if_match(&headers), Err(AppError::PreconditionRequired(_))));
        for value in ["3", "\"3\"", "W/\"3\""] {
            headers.insert(header::IF_MATCH, value.parse().unwrap());
            assert_eq!(if_match(&headers).unwrap(), 3, "{value}");
        }
        headers.insert(header::IF_MATCH, "*".parse().unwrap());
        assert!(matches!(if_match(&headers), Err(AppError::BadRequest(_))));
    }

    #[test]
    fn titles() {
        assert_eq!(clean_title("  hi  ").unwrap(), "hi");
        assert_eq!(clean_title("   ").unwrap(), "Untitled");
        assert!(clean_title(&"x".repeat(MAX_TITLE_CHARS + 1)).is_err());
    }
}
