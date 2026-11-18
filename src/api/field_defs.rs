use axum::Json;
use axum::extract::State;
use serde::{Deserialize, Serialize};
use sqlx::types::Json as SqlJson;
use utoipa::ToSchema;

use crate::app::SharedState;
use crate::auth::CurrentUser;
use crate::error::{AppError, AppResult, ErrorBody};
use crate::fields::{normalize, validate};
use crate::model::FieldDef;

#[derive(Serialize, Deserialize, ToSchema)]
pub struct FieldDefs {
    /// Goes up with every save. Send back the version you loaded; a save
    /// based on an older one is refused with 409.
    pub version: i64,
    pub fields: Vec<FieldDef>,
}

/// Your custom field definitions.
#[utoipa::path(get, path = "/fields", tag = "fields", security(("session" = [])),
    responses((status = 200, body = FieldDefs), (status = 401, body = ErrorBody)))]
pub async fn get_fields(State(state): State<SharedState>, user: CurrentUser) -> AppResult<Json<FieldDefs>> {
    let (version, SqlJson(fields)): (i64, SqlJson<Vec<FieldDef>>) =
        sqlx::query_as("SELECT field_defs_version, field_defs FROM users WHERE id = $1")
            .bind(user.id)
            .fetch_one(&state.pool)
            .await?;
    Ok(Json(FieldDefs { version, fields }))
}

/// Replaces your custom field definitions. Values already on tasks are
/// kept even when their field is removed.
#[utoipa::path(put, path = "/fields", tag = "fields", request_body = FieldDefs, security(("session" = [])),
    responses((status = 200, body = FieldDefs), (status = 400, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn put_fields(
    State(state): State<SharedState>,
    user: CurrentUser,
    Json(input): Json<FieldDefs>,
) -> AppResult<Json<FieldDefs>> {
    validate(&input.fields).map_err(|e| AppError::BadRequest(e.0))?;
    let fields = normalize(input.fields);
    let version: Option<i64> = sqlx::query_scalar(
        "UPDATE users SET field_defs = $3, field_defs_version = field_defs_version + 1
          WHERE id = $1 AND field_defs_version = $2
          RETURNING field_defs_version",
    )
    .bind(user.id)
    .bind(input.version)
    .bind(SqlJson(&fields))
    .fetch_optional(&state.pool)
    .await?;
    let version =
        version.ok_or_else(|| AppError::Conflict("your fields were changed elsewhere; reload them".into()))?;
    Ok(Json(FieldDefs { version, fields }))
}

pub async fn load(pool: &sqlx::PgPool, user_id: uuid::Uuid) -> sqlx::Result<Vec<FieldDef>> {
    let SqlJson(fields): SqlJson<Vec<FieldDef>> =
        sqlx::query_scalar("SELECT field_defs FROM users WHERE id = $1").bind(user_id).fetch_one(pool).await?;
    Ok(fields)
}
