//! Sign-in against a real OIDC provider: navikt/mock-oauth2-server, whose
//! login form lets each test choose the claims. The provider must be running
//! with interactiveLogin on, at STORMCROW_TEST_OIDC_ISSUER; compose.test.yaml
//! and CI start one.

mod common;

use std::collections::HashMap;

use axum::http::{Method, StatusCode, header};
use common::{TestApp, User, test_config};
use serde_json::{Value, json};
use sqlx::PgPool;
use url::Url;

fn issuer() -> String {
    std::env::var("STORMCROW_TEST_OIDC_ISSUER")
        .expect("set STORMCROW_TEST_OIDC_ISSUER to a mock-oauth2-server issuer, like http://localhost:8099/default")
}

fn app(pool: PgPool) -> TestApp {
    let mut config = test_config();
    config.oidc_issuer_url = issuer();
    TestApp::with_config(pool, config)
}

/// Starts a sign-in on one replica, signs in at the provider with the given
/// claims, and returns the callback path for the browser to follow.
async fn sign_in_at_provider(app: &TestApp, username: &str, claims: Value) -> String {
    let login = app.call(None, Method::GET, "/auth/login?return_to=/sent", None).await;
    assert_eq!(login.status, StatusCode::SEE_OTHER, "{}", login.text());
    let authorize = login.headers[header::LOCATION].to_str().unwrap().to_string();
    let query: HashMap<String, String> = Url::parse(&authorize).unwrap().query_pairs().into_owned().collect();
    assert_eq!(query["hd"], "bywatersolutions.com", "Google is told which domain to offer");
    assert_eq!(query["code_challenge_method"], "S256", "PKCE is used");
    assert!(query["scope"].contains("email"));

    let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
    let response =
        http.post(&authorize).form(&[("username", username), ("claims", &claims.to_string())]).send().await.unwrap();
    assert!(response.status().is_redirection(), "provider said {}", response.status());
    let callback = Url::parse(response.headers()[header::LOCATION].to_str().unwrap()).unwrap();
    assert_eq!(callback.path(), "/auth/callback");
    format!("{}?{}", callback.path(), callback.query().unwrap())
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn staff_sign_in_across_replicas(pool: PgPool) {
    let first = app(pool.clone());
    let second = app(pool);
    let callback = sign_in_at_provider(
        &first,
        "kyle-sub",
        json!({"email": "kyle@bywatersolutions.com", "email_verified": true, "hd": "bywatersolutions.com", "name": "Kyle Hall"}),
    )
    .await;

    // The callback lands on the other replica, as it may behind a load balancer
    let finished = second.call(None, Method::GET, &callback, None).await;
    assert_eq!(finished.status, StatusCode::SEE_OTHER, "{}", finished.text());
    assert_eq!(finished.headers[header::LOCATION], "/sent");
    let set_cookie = finished.headers[header::SET_COOKIE].to_str().unwrap();
    assert!(set_cookie.contains("HttpOnly") && set_cookie.contains("SameSite=Lax"), "{set_cookie}");
    let cookie = set_cookie.split(';').next().unwrap().to_string();
    let user = User { id: uuid::Uuid::nil(), cookie };

    let me = first.call(Some(&user), Method::GET, "/api/v1/me", None).await;
    me.expect(StatusCode::OK);
    assert_eq!(me.json()["name"], "Kyle Hall");
    assert_eq!(me.json()["email"], "kyle@bywatersolutions.com");

    let replay = second.call(None, Method::GET, &callback, None).await;
    assert_eq!(replay.headers[header::LOCATION], "/?signin_error=failed", "a sign-in can't be finished twice");
    assert!(!replay.headers.contains_key(header::SET_COOKIE));
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn everyone_else_is_refused(pool: PgPool) {
    let app = app(pool.clone());
    let refused = [
        ("personal Google account", json!({"email": "someone@gmail.com", "email_verified": true})),
        ("another Workspace domain", json!({"email": "a@evil.example", "email_verified": true, "hd": "evil.example"})),
        (
            "unverified email",
            json!({"email": "a@bywatersolutions.com", "email_verified": false, "hd": "bywatersolutions.com"}),
        ),
        ("no email", json!({"email_verified": true, "hd": "bywatersolutions.com"})),
    ];
    for (case, claims) in refused {
        let callback = sign_in_at_provider(&app, "outsider", claims).await;
        let finished = app.call(None, Method::GET, &callback, None).await;
        assert_eq!(finished.headers[header::LOCATION], "/?signin_error=not_allowed", "{case}");
        assert!(!finished.headers.contains_key(header::SET_COOKIE), "{case} got a session");
    }
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users").fetch_one(&pool).await.unwrap();
    assert_eq!(users, 0, "refused sign-ins create no account");

    let forged = app.call(None, Method::GET, "/auth/callback?code=made-up&state=made-up", None).await;
    assert_eq!(forged.headers[header::LOCATION], "/?signin_error=failed");
    let cancelled = app.call(None, Method::GET, "/auth/callback?error=access_denied", None).await;
    assert_eq!(cancelled.headers[header::LOCATION], "/?signin_error=cancelled");
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn sign_in_is_unavailable_without_the_provider(pool: PgPool) {
    let mut config = test_config();
    config.oidc_issuer_url = "http://127.0.0.1:9/nowhere".into();
    let app = TestApp::with_config(pool, config);
    let login = app.call(None, Method::GET, "/auth/login", None).await;
    login.expect(StatusCode::SERVICE_UNAVAILABLE);
}
