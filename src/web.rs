//! The frontend, built into the binary, plus the health endpoints.

use axum::Router;
use axum::extract::State;
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use rust_embed::RustEmbed;

use crate::app::SharedState;
use crate::error::AppError;

#[derive(RustEmbed)]
#[folder = "frontend/dist/"]
#[allow_missing = true]
struct Assets;

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

pub fn router() -> Router<SharedState> {
    Router::new().route("/livez", get(live)).route("/readyz", get(ready)).fallback(get(static_file))
}

/// The process is up. Deliberately checks nothing else, so a database outage
/// doesn't get every replica restarted.
async fn live() -> &'static str {
    "ok"
}

/// Ready for traffic: the database answers and its schema is current.
async fn ready(State(state): State<SharedState>) -> Response {
    let latest = MIGRATOR.iter().map(|m| m.version).max().unwrap_or(0);
    let applied: Result<Option<i64>, _> =
        sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations WHERE success").fetch_one(&state.pool).await;
    match applied {
        Ok(Some(version)) if version >= latest => (StatusCode::OK, "ok").into_response(),
        Ok(_) => {
            (StatusCode::SERVICE_UNAVAILABLE, "database schema is behind; run 'stormcrow migrate'").into_response()
        }
        Err(e) => {
            tracing::warn!(error = %e, "readiness check failed");
            (StatusCode::SERVICE_UNAVAILABLE, "database unavailable").into_response()
        }
    }
}

async fn static_file(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path.starts_with("api/") || path.starts_with("auth/") {
        return AppError::NotFound.into_response();
    }
    if let Some(file) = Assets::get(path).filter(|_| !path.is_empty()) {
        // Vite fingerprints everything under assets/, so those never change;
        // the rest, the service worker above all, must be checked every time
        let cache = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
        return (
            [(header::CONTENT_TYPE, file.metadata.mimetype().to_string()), (header::CACHE_CONTROL, cache.to_string())],
            file.data,
        )
            .into_response();
    }
    match Assets::get("index.html") {
        Some(index) => {
            ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], index.data)
                .into_response()
        }
        None => (StatusCode::NOT_FOUND, "the frontend was not built into this binary").into_response(),
    }
}
