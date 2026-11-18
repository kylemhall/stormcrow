mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use common::TestApp;
use serde_json::json;
use sqlx::PgPool;

fn capture(token: &str, content_type: &str, body: &str) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri("/api/v1/capture")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn tokens_and_capture(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let kyle = app.user("Kyle").await;

    app.call(Some(&kyle), Method::POST, "/api/v1/tokens", Some(json!({"name": "  "})))
        .await
        .expect(StatusCode::BAD_REQUEST);
    let created = app.call(Some(&kyle), Method::POST, "/api/v1/tokens", Some(json!({"name": "iPhone Siri"}))).await;
    created.expect(StatusCode::CREATED);
    let created = created.json();
    let token = created["token"].as_str().unwrap().to_string();
    assert!(token.starts_with("scw_") && token.len() > 40);
    assert!(token.starts_with(created["prefix"].as_str().unwrap()));

    let listed = app.call(Some(&kyle), Method::GET, "/api/v1/tokens", None).await;
    assert!(!listed.text().contains(&token), "the token is shown only once");
    let stored: Vec<Vec<u8>> = sqlx::query_scalar("SELECT token_hash FROM api_tokens").fetch_all(&pool).await.unwrap();
    assert!(!String::from_utf8_lossy(&stored[0]).contains(&token[4..]), "only a hash is stored");

    let spoken = app
        .send(capture(&token, "application/json", r#"{"text": "Call Banning back", "priority": "This week"}"#))
        .await;
    spoken.expect(StatusCode::CREATED);
    assert_eq!(spoken.text(), "Added to your Inbox as This week.");
    assert!(spoken.headers[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/plain"));

    let plain = app.send(capture(&token, "text/plain", "Renew the cert\nfor the staging proxy")).await;
    plain.expect(StatusCode::CREATED);
    assert_eq!(plain.text(), "Added to your Inbox.");

    let misheard = app.send(capture(&token, "application/json", r#"{"text": "Lunch", "priority": "purple"}"#)).await;
    assert!(misheard.text().contains("didn't understand the priority \"purple\""), "{}", misheard.text());

    app.send(capture(&token, "application/json", r#"{"text": "   "}"#)).await.expect(StatusCode::BAD_REQUEST);

    let inbox = app.call(Some(&kyle), Method::GET, "/api/v1/tasks?status=inbox", None).await.json();
    let titles: Vec<&str> = inbox.as_array().unwrap().iter().map(|t| t["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["Call Banning back", "Lunch", "Renew the cert"]);
    let renew = inbox.as_array().unwrap().iter().find(|t| t["title"] == "Renew the cert").unwrap();
    assert_eq!(renew["body"], "for the staging proxy");
    assert_eq!(inbox[0]["priority"], "this_week");

    let used = app.call(Some(&kyle), Method::GET, "/api/v1/tokens", None).await.json();
    assert!(used[0]["last_used_at"].is_string());

    let bad = app.send(capture("scw_wrong", "text/plain", "x")).await;
    bad.expect(StatusCode::UNAUTHORIZED);
    assert!(bad.text().contains("didn't accept that token"));
    app.send(capture("", "text/plain", "x")).await.expect(StatusCode::UNAUTHORIZED);

    let id = created["id"].as_str().unwrap();
    app.call(Some(&kyle), Method::DELETE, &format!("/api/v1/tokens/{id}"), None).await.expect(StatusCode::NO_CONTENT);
    app.send(capture(&token, "text/plain", "after revoking")).await.expect(StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn capture_is_rate_limited_per_token(pool: PgPool) {
    let app = TestApp::new(pool);
    let kyle = app.user("Kyle").await;
    let token = app.call(Some(&kyle), Method::POST, "/api/v1/tokens", Some(json!({"name": "a"}))).await.json();
    let token = token["token"].as_str().unwrap().to_string();
    for _ in 0..stormcrow::api::capture::CAPTURES_PER_HOUR {
        app.send(capture(&token, "text/plain", "x")).await.expect(StatusCode::CREATED);
    }
    app.send(capture(&token, "text/plain", "x")).await.expect(StatusCode::TOO_MANY_REQUESTS);

    let other = app.call(Some(&kyle), Method::POST, "/api/v1/tokens", Some(json!({"name": "b"}))).await.json();
    app.send(capture(other["token"].as_str().unwrap(), "text/plain", "x")).await.expect(StatusCode::CREATED);
}
