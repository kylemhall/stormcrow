//! Zoho settings and syncing.

mod common;

use axum::http::{Method, StatusCode};
use common::TestApp;
use serde_json::json;
use sqlx::PgPool;

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn projects_settings_are_checked(pool: PgPool) {
    let app = TestApp::new(pool);
    let kyle = app.user("Kyle").await;
    let input = |projects_url: &str, portal_id: &str| {
        json!({"client_id": "id", "client_secret": "s", "refresh_token": "r",
               "projects_url": projects_url, "portal_id": portal_id})
    };
    app.call(Some(&kyle), Method::PUT, "/api/v1/settings/zoho", Some(input("https://evil.example", "")))
        .await
        .expect(StatusCode::BAD_REQUEST);
    app.call(Some(&kyle), Method::PUT, "/api/v1/settings/zoho", Some(input("", "../1")))
        .await
        .expect(StatusCode::BAD_REQUEST);
    let saved = app
        .call(Some(&kyle), Method::PUT, "/api/v1/settings/zoho", Some(input("https://projects.zoho.eu", "700000001")))
        .await
        .expect(StatusCode::OK)
        .json();
    assert_eq!(saved["projects_url"], "https://projects.zoho.eu");
    assert_eq!(saved["portal_id"], "700000001");
    let defaults = app
        .call(Some(&kyle), Method::PUT, "/api/v1/settings/zoho", Some(input("", "")))
        .await
        .expect(StatusCode::OK)
        .json();
    assert_eq!(defaults["projects_url"], "https://projects.zoho.com");
}
