//! Who can reach what. Every API operation in the OpenAPI document is tried
//! without a session, with someone else's session, and with a capture token,
//! so a new endpoint can't be added without being covered here.

mod common;

use axum::http::{Method, StatusCode};
use common::TestApp;
use serde_json::{Value, json};
use sqlx::PgPool;

/// Every operation in the OpenAPI document, with path parameters filled in.
fn operations(task_id: &str, token_id: &str) -> Vec<(Method, String)> {
    let doc: Value = serde_json::from_str(&stormcrow::app::openapi_json()).unwrap();
    let mut out = Vec::new();
    for (path, ops) in doc["paths"].as_object().unwrap() {
        let path = path.replace("{id}", if path.starts_with("/api/v1/tokens") { token_id } else { task_id });
        for method in ops.as_object().unwrap().keys() {
            out.push((method.to_uppercase().parse().unwrap(), path.clone()));
        }
    }
    assert_eq!(out.len(), 25, "the API gained or lost an operation; check it is covered here");
    out
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn nothing_without_a_session(pool: PgPool) {
    let app = TestApp::new(pool);
    for (method, path) in operations("01JCZ3B5Q0V7S8T9W0X1Y2Z3A4", "00000000-0000-0000-0000-000000000000") {
        let response = app.call(None, method.clone(), &path, Some(json!({}))).await;
        assert_eq!(response.status, StatusCode::UNAUTHORIZED, "{method} {path} without a session: {}", response.text());
    }
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn a_capture_token_only_captures(pool: PgPool) {
    let app = TestApp::new(pool);
    let kyle = app.user("Kyle").await;
    let task = app.call(Some(&kyle), Method::POST, "/api/v1/tasks", Some(json!({"title": "Mine"}))).await.json();
    let token = app.call(Some(&kyle), Method::POST, "/api/v1/tokens", Some(json!({"name": "Siri"}))).await.json();
    let bearer = format!("Bearer {}", token["token"].as_str().unwrap());

    for (method, path) in operations(task["id"].as_str().unwrap(), token["id"].as_str().unwrap()) {
        let response = app
            .call_with(
                None,
                method.clone(),
                &path,
                Some(json!({"text": "x"})),
                &[("authorization", &bearer), ("x-stormcrow", "1")],
            )
            .await;
        if path == "/api/v1/capture" {
            assert_eq!(response.status, StatusCode::CREATED, "{}", response.text());
        } else {
            assert_eq!(
                response.status,
                StatusCode::UNAUTHORIZED,
                "{method} {path} with a capture token: {}",
                response.text()
            );
        }
    }
    let inbox = app.call(Some(&kyle), Method::GET, "/api/v1/tasks", None).await.json();
    assert_eq!(inbox.as_array().unwrap().len(), 2, "the token added one item and changed nothing else");
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn one_user_cannot_touch_anothers_tasks(pool: PgPool) {
    let app = TestApp::new(pool);
    let kyle = app.user("Kyle").await;
    let mallory = app.user("Mallory").await;
    let task = app
        .call(Some(&kyle), Method::POST, "/api/v1/tasks", Some(json!({"title": "Private", "body": "secret notes"})))
        .await
        .json();
    let id = task["id"].as_str().unwrap();
    let kyle_token = app.call(Some(&kyle), Method::POST, "/api/v1/tokens", Some(json!({"name": "Siri"}))).await.json();
    let kyle_token_id = kyle_token["id"].as_str().unwrap();

    let attempts = [
        (Method::GET, format!("/api/v1/tasks/{id}"), None, StatusCode::NOT_FOUND),
        (Method::PATCH, format!("/api/v1/tasks/{id}"), Some(json!({"title": "pwned"})), StatusCode::NOT_FOUND),
        (Method::DELETE, format!("/api/v1/tasks/{id}"), None, StatusCode::NOT_FOUND),
        (Method::POST, format!("/api/v1/tasks/{id}/move"), Some(json!({"status": "done"})), StatusCode::NOT_FOUND),
        (Method::DELETE, format!("/api/v1/tokens/{kyle_token_id}"), None, StatusCode::NOT_FOUND),
    ];
    for (method, path, body, want) in attempts {
        let response = app
            .call_with(Some(&mallory), method.clone(), &path, body, &[("x-stormcrow", "1"), ("if-match", "1")])
            .await;
        assert_eq!(response.status, want, "{method} {path} as another user: {}", response.text());
    }

    // Reusing the id for her own task must not reach or reveal Kyle's
    let own =
        app.call(Some(&mallory), Method::POST, "/api/v1/tasks", Some(json!({"id": id, "title": "Mine now?"}))).await;
    own.expect(StatusCode::CREATED);
    assert_eq!(own.json()["title"], "Mine now?");

    let theirs = app.call(Some(&mallory), Method::GET, "/api/v1/tasks", None).await.text();
    assert!(!theirs.contains("secret notes"), "another user's list leaked into hers: {theirs}");
    let tokens = app.call(Some(&mallory), Method::GET, "/api/v1/tokens", None).await.json();
    assert_eq!(tokens, json!([]));

    // Kyle's task is exactly as it was
    let after = app.call(Some(&kyle), Method::GET, &format!("/api/v1/tasks/{id}"), None).await.json();
    assert_eq!(after["title"], "Private");
    assert_eq!(after["version"], 1);
    assert_eq!(after["status"], "inbox");
    let export = app.call(Some(&mallory), Method::GET, "/api/v1/export", None).await;
    assert!(!String::from_utf8_lossy(&export.bytes).contains("secret notes"));
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn changes_need_the_csrf_header(pool: PgPool) {
    let app = TestApp::new(pool);
    let kyle = app.user("Kyle").await;
    let response = app.call_with(Some(&kyle), Method::POST, "/api/v1/tasks", Some(json!({"title": "x"})), &[]).await;
    response.expect(StatusCode::FORBIDDEN);
    app.call_with(Some(&kyle), Method::POST, "/auth/logout", None, &[]).await.expect(StatusCode::FORBIDDEN);
    app.call_with(Some(&kyle), Method::GET, "/api/v1/tasks", None, &[]).await.expect(StatusCode::OK);
    assert_eq!(app.call(Some(&kyle), Method::GET, "/api/v1/tasks", None).await.json(), json!([]));
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn sessions_end(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let kyle = app.user("Kyle").await;
    app.call(Some(&kyle), Method::GET, "/api/v1/me", None).await.expect(StatusCode::OK);

    let logout = app.call(Some(&kyle), Method::POST, "/auth/logout", None).await;
    logout.expect(StatusCode::NO_CONTENT);
    assert!(logout.headers["set-cookie"].to_str().unwrap().contains("Max-Age=0"));
    app.call(Some(&kyle), Method::GET, "/api/v1/me", None).await.expect(StatusCode::UNAUTHORIZED);

    let expired = app.user("Kyle").await;
    sqlx::query("UPDATE sessions SET expires_at = now() - interval '1 second'").execute(&pool).await.unwrap();
    app.call(Some(&expired), Method::GET, "/api/v1/me", None).await.expect(StatusCode::UNAUTHORIZED);

    let idle = app.user("Kyle").await;
    sqlx::query("UPDATE sessions SET last_used_at = now() - interval '15 days' WHERE expires_at > now()")
        .execute(&pool)
        .await
        .unwrap();
    app.call(Some(&idle), Method::GET, "/api/v1/me", None).await.expect(StatusCode::UNAUTHORIZED);

    let mut forged = app.user("Kyle").await;
    forged.cookie = "stormcrow=not-a-real-session".into();
    app.call(Some(&forged), Method::GET, "/api/v1/me", None).await.expect(StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn unknown_api_paths_are_json_404s(pool: PgPool) {
    let app = TestApp::new(pool);
    let response = app.call(None, Method::GET, "/api/v1/nope", None).await;
    response.expect(StatusCode::NOT_FOUND);
    assert_eq!(response.json()["error"], "not found");
}
