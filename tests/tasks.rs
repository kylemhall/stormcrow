mod common;

use axum::http::{Method, StatusCode, header};
use common::TestApp;
use serde_json::{Value, json};
use sqlx::PgPool;

fn ids(list: &Value) -> Vec<String> {
    list.as_array().unwrap().iter().map(|t| t["title"].as_str().unwrap().to_string()).collect()
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn create_list_and_replay(pool: PgPool) {
    let app = TestApp::new(pool);
    let kyle = app.user("Kyle").await;

    let id = "01JCZ3B5Q0V7S8T9W0X1Y2Z3A4";
    let created =
        app.call(Some(&kyle), Method::POST, "/api/v1/tasks", Some(json!({"id": id, "title": "  First  "}))).await;
    created.expect(StatusCode::CREATED);
    let task = created.json();
    assert_eq!(task["title"], "First");
    assert_eq!(task["status"], "inbox");
    assert_eq!(task["priority"], "whenever");
    assert_eq!(task["version"], 1);
    assert_eq!(created.headers[header::ETAG], "\"1\"");

    let replay =
        app.call(Some(&kyle), Method::POST, "/api/v1/tasks", Some(json!({"id": id, "title": "Different"}))).await;
    replay.expect(StatusCode::OK);
    assert_eq!(replay.json()["title"], "First", "replaying a create returns the task unchanged");

    app.call(Some(&kyle), Method::POST, "/api/v1/tasks", Some(json!({"id": "not-a-ulid", "title": "x"})))
        .await
        .expect(StatusCode::BAD_REQUEST);

    app.call(Some(&kyle), Method::POST, "/api/v1/tasks", Some(json!({"title": "Second"})))
        .await
        .expect(StatusCode::CREATED);
    app.call(Some(&kyle), Method::POST, "/api/v1/tasks", Some(json!({"title": "Urgent", "priority": "now"})))
        .await
        .expect(StatusCode::CREATED);
    app.call(Some(&kyle), Method::POST, "/api/v1/tasks", Some(json!({"title": "Later", "status": "backlog"})))
        .await
        .expect(StatusCode::CREATED);

    let inbox = app.call(Some(&kyle), Method::GET, "/api/v1/tasks?status=inbox", None).await.json();
    assert_eq!(ids(&inbox), ["Urgent", "Second", "First"], "priority first, then newest at the top");
    let all = app.call(Some(&kyle), Method::GET, "/api/v1/tasks", None).await.json();
    assert_eq!(all.as_array().unwrap().len(), 4);
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn versioned_writes(pool: PgPool) {
    let app = TestApp::new(pool);
    let kyle = app.user("Kyle").await;
    let task = app.call(Some(&kyle), Method::POST, "/api/v1/tasks", Some(json!({"title": "Draft"}))).await.json();
    let path = format!("/api/v1/tasks/{}", task["id"].as_str().unwrap());

    app.call(Some(&kyle), Method::PATCH, &path, Some(json!({"title": "No version"})))
        .await
        .expect(StatusCode::PRECONDITION_REQUIRED);

    let updated = app
        .call_with(
            Some(&kyle),
            Method::PATCH,
            &path,
            Some(json!({"title": "Edited", "body": "\r\nline\r\n", "priority": "today",
                        "fields": {"slack": [{"url": " https://x.slack.com/archives/C1/p1694000000000100 ", "label": "a"}, {"url": "  "}]}})),
            &[("x-stormcrow", "1"), ("if-match", "\"1\"")],
        )
        .await;
    updated.expect(StatusCode::OK);
    let updated = updated.json();
    assert_eq!(updated["version"], 2);
    assert_eq!(updated["title"], "Edited");
    assert_eq!(updated["body"], "line");
    assert_eq!(updated["priority"], "today");
    assert_ne!(updated["priority_set_at"], task["priority_set_at"], "changing priority records when");
    assert_eq!(
        updated["fields"],
        json!({"slack": [{"url": "https://x.slack.com/archives/C1/p1694000000000100", "label": "a"}]})
    );

    // Another device still holds version 1
    let stale = app
        .call_with(
            Some(&kyle),
            Method::PATCH,
            &path,
            Some(json!({"title": "Mine"})),
            &[("x-stormcrow", "1"), ("if-match", "1")],
        )
        .await;
    stale.expect(StatusCode::PRECONDITION_FAILED);
    assert_eq!(stale.json()["current"]["title"], "Edited", "a 412 carries the task as it is now");
    let unchanged = app.call(Some(&kyle), Method::GET, &path, None).await.json();
    assert_eq!(unchanged["title"], "Edited", "a stale write changes nothing");

    let same_priority = app
        .call_with(
            Some(&kyle),
            Method::PATCH,
            &path,
            Some(json!({"priority": "today"})),
            &[("x-stormcrow", "1"), ("if-match", "2")],
        )
        .await
        .json();
    assert_eq!(
        same_priority["priority_set_at"], updated["priority_set_at"],
        "re-saving the same priority keeps the date"
    );

    app.call_with(Some(&kyle), Method::DELETE, &path, None, &[("x-stormcrow", "1"), ("if-match", "1")])
        .await
        .expect(StatusCode::PRECONDITION_FAILED);
    app.call_with(Some(&kyle), Method::DELETE, &path, None, &[("x-stormcrow", "1"), ("if-match", "3")])
        .await
        .expect(StatusCode::NO_CONTENT);
    app.call(Some(&kyle), Method::GET, &path, None).await.expect(StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn moving_and_reordering(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let kyle = app.user("Kyle").await;
    let mut created = Vec::new();
    for title in ["C", "B", "A"] {
        created.push(app.call(Some(&kyle), Method::POST, "/api/v1/tasks", Some(json!({"title": title}))).await.json());
    }
    let id = |title: &str| created.iter().find(|t| t["title"] == title).unwrap()["id"].as_str().unwrap().to_string();
    let inbox = || async { ids(&app.call(Some(&kyle), Method::GET, "/api/v1/tasks?status=inbox", None).await.json()) };
    assert_eq!(inbox().await, ["A", "B", "C"]);

    // Drop C between A and B
    let moved = app
        .call(
            Some(&kyle),
            Method::POST,
            &format!("/api/v1/tasks/{}/move", id("C")),
            Some(json!({"status": "inbox", "after_id": id("A"), "before_id": id("B")})),
        )
        .await
        .json();
    assert_eq!(moved["version"], 1, "reordering within a list doesn't change the version");
    assert_eq!(inbox().await, ["A", "C", "B"]);

    // Squeeze the gaps shut, then move again: the list has to be renumbered
    sqlx::query("UPDATE tasks SET sort_order = CASE title WHEN 'A' THEN 1 WHEN 'C' THEN 2 ELSE 3 END")
        .execute(&pool)
        .await
        .unwrap();
    app.call(
        Some(&kyle),
        Method::POST,
        &format!("/api/v1/tasks/{}/move", id("B")),
        Some(json!({"status": "inbox", "after_id": id("A"), "before_id": id("C")})),
    )
    .await
    .expect(StatusCode::OK);
    assert_eq!(inbox().await, ["A", "B", "C"]);

    // Changing lists raises the version and puts the task at the top
    let focus = app
        .call(Some(&kyle), Method::POST, &format!("/api/v1/tasks/{}/move", id("A")), Some(json!({"status": "focus"})))
        .await
        .json();
    assert_eq!(focus["status"], "focus");
    assert_eq!(focus["version"], 2);
    assert_eq!(inbox().await, ["B", "C"]);
    let to_top = app
        .call(Some(&kyle), Method::POST, &format!("/api/v1/tasks/{}/move", id("C")), Some(json!({"status": "inbox"})))
        .await
        .json();
    assert_eq!(to_top["version"], 1);
    assert_eq!(inbox().await, ["C", "B"]);

    app.call(Some(&kyle), Method::POST, "/api/v1/tasks/nope/move", Some(json!({"status": "inbox"})))
        .await
        .expect(StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn field_definitions(pool: PgPool) {
    let app = TestApp::new(pool);
    let kyle = app.user("Kyle").await;
    let fields = app.call(Some(&kyle), Method::GET, "/api/v1/fields", None).await.json();
    assert_eq!(fields["version"], 1);
    assert_eq!(fields["fields"][0]["key"], "zoho", "new users start with the default fields");

    let mut new_fields = fields["fields"].as_array().unwrap().clone();
    new_fields.push(json!({"key": "notes", "label": "", "type": "text"}));
    let saved =
        app.call(Some(&kyle), Method::PUT, "/api/v1/fields", Some(json!({"version": 1, "fields": new_fields}))).await;
    saved.expect(StatusCode::OK);
    assert_eq!(saved.json()["version"], 2);
    assert_eq!(saved.json()["fields"][3]["label"], "notes", "an empty label becomes the key");

    app.call(Some(&kyle), Method::PUT, "/api/v1/fields", Some(json!({"version": 1, "fields": []})))
        .await
        .expect(StatusCode::CONFLICT);
    app.call(
        Some(&kyle),
        Method::PUT,
        "/api/v1/fields",
        Some(json!({"version": 2, "fields": [{"key": "title", "type": "text"}]})),
    )
    .await
    .expect(StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn resolve_and_zoho_settings(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let kyle = app.user("Kyle").await;

    let resolved = app
        .call(
            Some(&kyle),
            Method::POST,
            "/api/v1/resolve",
            Some(json!({"field_key": "claude_session", "url": "https://claude.ai/code/session_abc123"})),
        )
        .await
        .json();
    assert_eq!(resolved["value"]["label"], "session_abc123");
    let unresolved = app
        .call(
            Some(&kyle),
            Method::POST,
            "/api/v1/resolve",
            Some(json!({"field_key": "zoho", "url": "https://desk.zoho.com/agent/o/d/tickets/details/1"})),
        )
        .await
        .json();
    assert_eq!(
        unresolved["value"]["url"], "https://desk.zoho.com/agent/o/d/tickets/details/1",
        "the URL is kept to save anyway"
    );
    assert!(unresolved["error"].as_str().unwrap().contains("not configured"));
    app.call(Some(&kyle), Method::POST, "/api/v1/resolve", Some(json!({"field_key": "nope", "url": "https://x"})))
        .await
        .expect(StatusCode::NOT_FOUND);

    let settings = app.call(Some(&kyle), Method::GET, "/api/v1/settings/zoho", None).await.json();
    assert_eq!(settings["configured"], false);

    app.call(Some(&kyle), Method::PUT, "/api/v1/settings/zoho",
        Some(json!({"client_id": "id", "client_secret": "s", "refresh_token": "t", "desk_url": "http://169.254.169.254"})))
        .await
        .expect(StatusCode::BAD_REQUEST);

    let saved = app
        .call(Some(&kyle), Method::PUT, "/api/v1/settings/zoho",
            Some(json!({"client_id": "1000.ABC", "client_secret": "very-secret-value", "refresh_token": "1000.refresh-value"})))
        .await;
    saved.expect(StatusCode::OK);
    let text = saved.text();
    assert!(!text.contains("very-secret-value") && !text.contains("refresh-value"), "secrets never come back: {text}");
    assert_eq!(saved.json()["configured"], true);
    assert_eq!(saved.json()["desk_url"], "https://desk.zoho.com");

    let stored: Vec<u8> = sqlx::query_scalar("SELECT ciphertext FROM zoho_credentials").fetch_one(&pool).await.unwrap();
    assert!(!String::from_utf8_lossy(&stored).contains("very-secret-value"), "credentials are encrypted at rest");

    app.call(Some(&kyle), Method::DELETE, "/api/v1/settings/zoho", None).await.expect(StatusCode::NO_CONTENT);
    assert_eq!(app.call(Some(&kyle), Method::GET, "/api/v1/settings/zoho", None).await.json()["configured"], false);
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn health(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    app.call(None, Method::GET, "/livez", None).await.expect(StatusCode::OK);
    app.call(None, Method::GET, "/readyz", None).await.expect(StatusCode::OK);
    sqlx::query("DELETE FROM _sqlx_migrations").execute(&pool).await.unwrap();
    app.call(None, Method::GET, "/readyz", None).await.expect(StatusCode::SERVICE_UNAVAILABLE);
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn links_must_be_web_or_email_addresses(pool: PgPool) {
    let app = TestApp::new(pool);
    let kyle = app.user("Kyle").await;
    let link = |url: &str| json!({"title": "t", "fields": {"zoho": [{"url": url, "label": "x"}]}});
    for bad in ["javascript:alert(1)", "JavaScript:alert(1)", "data:text/html,x", "//example.com", "file:///etc/passwd"]
    {
        let refused = app.call(Some(&kyle), Method::POST, "/api/v1/tasks", Some(link(bad))).await;
        refused.expect(StatusCode::BAD_REQUEST);
    }
    let created = app.call(Some(&kyle), Method::POST, "/api/v1/tasks", Some(link("HTTPS://desk.zoho.com/x"))).await;
    created.expect(StatusCode::CREATED);
    let id = created.json()["id"].as_str().unwrap().to_string();
    let patch = json!({"fields": {"zoho": [{"url": "javascript:alert(1)"}]}});
    app.call_with(
        Some(&kyle),
        Method::PATCH,
        &format!("/api/v1/tasks/{id}"),
        Some(patch),
        &[(stormcrow::auth::CSRF_HEADER, "1"), ("if-match", "1")],
    )
    .await
    .expect(StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn lists_have_a_size_limit(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let kyle = app.user("Kyle").await;
    let liz = app.user("Liz").await;
    sqlx::query(
        "INSERT INTO tasks (user_id, id, title, status, priority_set_at, sort_order, created_at, updated_at)
         SELECT $1, 'filler-' || n, 'filler', 'done', now(), n, now(), now() FROM generate_series(1, $2) n",
    )
    .bind(kyle.id)
    .bind(stormcrow::api::tasks::MAX_TASKS_PER_USER as i32)
    .execute(&pool)
    .await
    .unwrap();

    let full = app.call(Some(&kyle), Method::POST, "/api/v1/tasks", Some(json!({"title": "one more"}))).await;
    full.expect(StatusCode::BAD_REQUEST);
    let sent = json!({"recipient_id": kyle.id, "title": "for you"});
    app.call(Some(&liz), Method::POST, "/api/v1/submissions", Some(sent)).await.expect(StatusCode::BAD_REQUEST);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks WHERE user_id = $1")
        .bind(kyle.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, stormcrow::api::tasks::MAX_TASKS_PER_USER, "nothing was added past the limit");
    let sent: i64 = sqlx::query_scalar("SELECT count(*) FROM submissions").fetch_one(&pool).await.unwrap();
    assert_eq!(sent, 0, "a refused submission leaves nothing in Sent");
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn https_deployments_send_hsts(pool: PgPool) {
    let plain = TestApp::new(pool.clone());
    assert!(!plain.call(None, Method::GET, "/livez", None).await.headers.contains_key("strict-transport-security"));
    let mut config = common::test_config();
    config.public_url = "https://stormcrow.example.org/".parse().unwrap();
    let secure = TestApp::with_config(pool, config);
    let live = secure.call(None, Method::GET, "/livez", None).await;
    assert_eq!(live.headers["strict-transport-security"], "max-age=31536000");
}
