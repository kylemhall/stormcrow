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

/// A browser part way through signing in: the callback path the provider
/// sends it to, and the cookie it was given when it began.
struct Callback {
    path: String,
    browser: User,
}

fn staff(name: &str) -> Value {
    json!({"email": format!("{}@bywatersolutions.com", name.to_lowercase()), "email_verified": true,
           "hd": "bywatersolutions.com", "name": name})
}

/// Starts a sign-in on one replica and signs in at the provider with the
/// given claims.
async fn sign_in_at_provider(app: &TestApp, username: &str, claims: Value) -> Callback {
    let login = app.call(None, Method::GET, "/auth/login?return_to=/sent", None).await;
    assert_eq!(login.status, StatusCode::SEE_OTHER, "{}", login.text());
    let set_cookie = login.headers[header::SET_COOKIE].to_str().unwrap();
    assert!(set_cookie.starts_with("stormcrow-login=") && set_cookie.contains("HttpOnly"), "{set_cookie}");
    let browser = User { id: uuid::Uuid::nil(), cookie: set_cookie.split(';').next().unwrap().to_string() };
    let authorize = login.headers[header::LOCATION].to_str().unwrap().to_string();
    let query: HashMap<String, String> = Url::parse(&authorize).unwrap().query_pairs().into_owned().collect();
    assert_eq!(query["hd"], "bywatersolutions.com", "Google is told which domain to offer");
    assert_eq!(query["code_challenge_method"], "S256", "PKCE is used");
    assert!(query["scope"].contains("email"));
    assert!(query["scope"].contains("offline_access"), "a refresh token is asked for, for the re-check");

    let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
    let response =
        http.post(&authorize).form(&[("username", username), ("claims", &claims.to_string())]).send().await.unwrap();
    assert!(response.status().is_redirection(), "provider said {}", response.status());
    let callback = Url::parse(response.headers()[header::LOCATION].to_str().unwrap()).unwrap();
    assert_eq!(callback.path(), "/auth/callback");
    Callback { path: format!("{}?{}", callback.path(), callback.query().unwrap()), browser }
}

/// Signs someone in all the way and returns their session.
async fn sign_in(app: &TestApp, pool: &PgPool, name: &str) -> User {
    let callback = sign_in_at_provider(app, &format!("{name}-sub"), staff(name)).await;
    let finished = app.call(Some(&callback.browser), Method::GET, &callback.path, None).await;
    assert_eq!(finished.status, StatusCode::SEE_OTHER, "{}", finished.text());
    let cookie = finished.headers[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_string();
    let id = sqlx::query_scalar("SELECT id FROM users WHERE subject = $1")
        .bind(format!("{name}-sub"))
        .fetch_one(pool)
        .await
        .unwrap();
    User { id, cookie }
}

/// Makes the last answer from the provider look this old.
async fn age_verification(pool: &PgPool, user: &User, hours: i32) {
    sqlx::query(
        "UPDATE users SET verified_at = now() - make_interval(hours => $2), recheck_started_at = NULL WHERE id = $1",
    )
    .bind(user.id)
    .bind(hours)
    .execute(pool)
    .await
    .unwrap();
}

async fn verified_seconds_ago(pool: &PgPool, user: &User) -> f64 {
    sqlx::query_scalar("SELECT extract(epoch FROM now() - verified_at)::float8 FROM users WHERE id = $1")
        .bind(user.id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn sessions(pool: &PgPool, user: &User) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM sessions WHERE user_id = $1").bind(user.id).fetch_one(pool).await.unwrap()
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
    let finished = second.call(Some(&callback.browser), Method::GET, &callback.path, None).await;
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

    let replay = second.call(Some(&callback.browser), Method::GET, &callback.path, None).await;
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
        let finished = app.call(Some(&callback.browser), Method::GET, &callback.path, None).await;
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

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn only_the_browser_that_began_a_sign_in_can_finish_it(pool: PgPool) {
    let app = app(pool.clone());
    let callback = sign_in_at_provider(&app, "kyle-sub", staff("Kyle")).await;

    // Someone sent the callback link opens it in a browser of their own
    let elsewhere = app.call(None, Method::GET, &callback.path, None).await;
    assert_eq!(elsewhere.headers[header::LOCATION], "/?signin_error=failed");
    assert!(!elsewhere.headers.contains_key(header::SET_COOKIE), "they must not be signed in as the sender");

    let other_browser = sign_in_at_provider(&app, "liz-sub", staff("Liz")).await.browser;
    let swapped = app.call(Some(&other_browser), Method::GET, &callback.path, None).await;
    assert_eq!(swapped.headers[header::LOCATION], "/?signin_error=failed", "another browser's cookie doesn't fit");

    let finished = app.call(Some(&callback.browser), Method::GET, &callback.path, None).await;
    assert_eq!(finished.headers[header::LOCATION], "/sent", "the right browser still can");
    let cookies: Vec<&str> = finished.headers.get_all(header::SET_COOKIE).iter().map(|v| v.to_str().unwrap()).collect();
    assert!(cookies.iter().any(|c| c.starts_with("stormcrow-login=;") && c.contains("Max-Age=0")), "{cookies:?}");
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn the_provider_is_asked_again_after_the_recheck_interval(pool: PgPool) {
    let app = app(pool.clone());
    let kyle = sign_in(&app, &pool, "Kyle").await;
    let created = app.call(Some(&kyle), Method::POST, "/api/v1/tokens", Some(json!({"name": "Siri"}))).await;
    let token = created.json()["token"].as_str().unwrap().to_string();
    let capture = [("authorization", format!("Bearer {token}")), ("content-type", "text/plain".to_string())];
    let capture: Vec<(&str, &str)> = capture.iter().map(|(k, v)| (*k, v.as_str())).collect();

    let stored: Vec<u8> = sqlx::query_scalar("SELECT refresh_ciphertext FROM users WHERE id = $1")
        .bind(kyle.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!stored.is_empty() && !String::from_utf8_lossy(&stored).contains("eyJ"), "the refresh token is encrypted");

    // Still vouched for: the answer is renewed and nothing else changes
    age_verification(&pool, &kyle, 2).await;
    app.call(Some(&kyle), Method::GET, "/api/v1/me", None).await.expect(StatusCode::OK);
    assert!(verified_seconds_ago(&pool, &kyle).await < 60.0, "a re-check that passes is recorded");
    age_verification(&pool, &kyle, 2).await;
    app.call_with(None, Method::POST, "/api/v1/capture", Some(json!("x")), &capture).await.expect(StatusCode::CREATED);
    assert!(verified_seconds_ago(&pool, &kyle).await < 60.0, "a capture token triggers the re-check too");

    // The provider no longer honors the refresh token, as when an account is suspended
    stormcrow::auth::store_refresh_token(&pool, &app.state.config, kyle.id, "revoked").await.unwrap();
    age_verification(&pool, &kyle, 2).await;
    app.call(Some(&kyle), Method::GET, "/api/v1/me", None).await.expect(StatusCode::UNAUTHORIZED);
    assert_eq!(sessions(&pool, &kyle).await, 0, "every session is ended");
    app.call_with(None, Method::POST, "/api/v1/capture", Some(json!("x")), &capture)
        .await
        .expect(StatusCode::UNAUTHORIZED);

    // Signing in again brings everything back, capture tokens included
    let kyle = sign_in(&app, &pool, "Kyle").await;
    app.call(Some(&kyle), Method::GET, "/api/v1/me", None).await.expect(StatusCode::OK);
    app.call_with(None, Method::POST, "/api/v1/capture", Some(json!("x")), &capture).await.expect(StatusCode::CREATED);
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn a_provider_outage_is_tolerated_for_a_day(pool: PgPool) {
    let mut config = test_config();
    config.oidc_issuer_url = "http://127.0.0.1:9/nowhere".into();
    let app = TestApp::with_config(pool.clone(), config);
    let kyle = app.user("Kyle").await;
    stormcrow::auth::store_refresh_token(&pool, &app.state.config, kyle.id, "anything").await.unwrap();

    age_verification(&pool, &kyle, 2).await;
    app.call(Some(&kyle), Method::GET, "/api/v1/me", None).await.expect(StatusCode::OK);
    assert!(verified_seconds_ago(&pool, &kyle).await > 3600.0, "an outage is not a passed re-check");

    age_verification(&pool, &kyle, 26).await;
    app.call(Some(&kyle), Method::GET, "/api/v1/me", None).await.expect(StatusCode::UNAUTHORIZED);
    assert_eq!(sessions(&pool, &kyle).await, 1, "the session waits for the provider to come back");
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn nobody_stays_signed_in_without_a_way_to_recheck(pool: PgPool) {
    let app = app(pool.clone());
    let kyle = app.user("Kyle").await;
    app.call(Some(&kyle), Method::GET, "/api/v1/me", None).await.expect(StatusCode::OK);
    age_verification(&pool, &kyle, 2).await;
    app.call(Some(&kyle), Method::GET, "/api/v1/me", None).await.expect(StatusCode::UNAUTHORIZED);
    assert_eq!(sessions(&pool, &kyle).await, 0);
}
