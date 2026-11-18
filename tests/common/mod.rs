//! Helpers shared by the integration tests. Each test gets a fresh database
//! from sqlx::test, so tests never see each other's data.

#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{Cursor, Write};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::Value;
use sqlx::PgPool;
use stormcrow::app::{self, AppState, SharedState};
use stormcrow::auth;
use stormcrow::config::{self, Config};
use tower::ServiceExt;
use uuid::Uuid;

pub fn test_config() -> Config {
    let env: HashMap<&str, &str> = HashMap::from([
        ("DATABASE_URL", "postgres://unused"),
        ("PUBLIC_URL", "http://localhost:8080"),
        ("OIDC_ISSUER_URL", "http://localhost:9999/default"),
        ("OIDC_CLIENT_ID", "stormcrow"),
        ("OIDC_CLIENT_SECRET", "secret"),
        ("OIDC_REQUIRED_CLAIM_VALUE", "bywatersolutions.com"),
        ("ENCRYPTION_KEY", "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY="),
    ]);
    config::from_lookup(|name| env.get(name).map(|v| v.to_string())).unwrap_or_else(|_| panic!("test config is valid"))
}

pub struct TestApp {
    pub state: SharedState,
    pub router: Router,
}

impl TestApp {
    pub fn new(pool: PgPool) -> Self {
        Self::with_config(pool, test_config())
    }

    pub fn with_config(pool: PgPool, config: Config) -> Self {
        let state = AppState::new(pool, config).unwrap();
        TestApp { router: app::router(state.clone()), state }
    }

    pub async fn user(&self, name: &str) -> User {
        let email = format!("{}@bywatersolutions.com", name.to_lowercase());
        let id =
            auth::upsert_user(&self.state.pool, "http://localhost:9999/default", &format!("sub-{name}"), &email, name)
                .await
                .unwrap();
        let token = auth::create_session(&self.state.pool, &self.state.config, id).await.unwrap();
        User { id, cookie: format!("{}={token}", auth::cookie_name(&self.state.config)) }
    }

    pub async fn send(&self, request: Request<Body>) -> Response {
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = response.into_body().collect().await.unwrap().to_bytes().to_vec();
        Response { status, headers, bytes }
    }

    /// A JSON request as the given user, with the CSRF header a real client
    /// sends.
    pub async fn call(&self, user: Option<&User>, method: Method, path: &str, body: Option<Value>) -> Response {
        self.send(build(user, method, path, body, &[(auth::CSRF_HEADER, "1")])).await
    }

    pub async fn call_with(
        &self,
        user: Option<&User>,
        method: Method,
        path: &str,
        body: Option<Value>,
        headers: &[(&str, &str)],
    ) -> Response {
        self.send(build(user, method, path, body, headers)).await
    }
}

pub fn build(
    user: Option<&User>,
    method: Method,
    path: &str,
    body: Option<Value>,
    headers: &[(&str, &str)],
) -> Request<Body> {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(user) = user {
        request = request.header(header::COOKIE, &user.cookie);
    }
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    match body {
        Some(body) => request
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap(),
        None => request.body(Body::empty()).unwrap(),
    }
}

#[derive(Clone, Debug)]
pub struct User {
    pub id: Uuid,
    pub cookie: String,
}

#[derive(Debug)]
pub struct Response {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub bytes: Vec<u8>,
}

impl Response {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.bytes)
            .unwrap_or_else(|e| panic!("{e}: {} {}", self.status, String::from_utf8_lossy(&self.bytes)))
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }

    #[track_caller]
    pub fn expect(&self, status: StatusCode) -> &Self {
        assert_eq!(self.status, status, "body: {}", self.text());
        self
    }
}

pub fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, contents) in files {
        writer.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        writer.write_all(contents.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

pub fn multipart_zip(user: &User, bytes: Vec<u8>) -> Request<Body> {
    let boundary = "stormcrowtestboundary";
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"data.zip\"\r\nContent-Type: application/zip\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(&bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    Request::builder()
        .method(Method::POST)
        .uri("/api/v1/import")
        .header(header::COOKIE, &user.cookie)
        .header(auth::CSRF_HEADER, "1")
        .header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
        .body(Body::from(body))
        .unwrap()
}
