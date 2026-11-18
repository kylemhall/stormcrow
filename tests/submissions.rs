mod common;

use std::collections::BTreeSet;

use axum::http::{Method, StatusCode};
use common::TestApp;
use serde_json::{Value, json};
use sqlx::PgPool;

fn keys(value: &Value) -> BTreeSet<String> {
    value.as_object().unwrap().keys().cloned().collect()
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn send_to_someone_and_follow_it(pool: PgPool) {
    let app = TestApp::new(pool);
    let liz = app.user("Liz").await;
    let kyle = app.user("Kyle").await;

    let people = app.call(Some(&liz), Method::GET, "/api/v1/people", None).await.json();
    assert_eq!(people.as_array().unwrap().len(), 1, "everyone but yourself");
    assert_eq!(people[0]["name"], "Kyle");

    let sent = app
        .call(Some(&liz), Method::POST, "/api/v1/submissions",
            Some(json!({"recipient_id": kyle.id, "title": "Look at the SIP logs", "body": "Banning again", "priority": "today"})))
        .await;
    sent.expect(StatusCode::CREATED);
    let sent = sent.json();
    assert_eq!(sent["status"], "inbox");
    assert_eq!(sent["recipient"]["name"], "Kyle");

    let inbox = app.call(Some(&kyle), Method::GET, "/api/v1/tasks?status=inbox", None).await.json();
    let task = &inbox[0];
    assert_eq!(task["title"], "Look at the SIP logs");
    assert_eq!(task["priority"], "today");
    assert_eq!(task["submitted_by"]["name"], "Liz");
    let path = format!("/api/v1/tasks/{}", task["id"].as_str().unwrap());

    // Kyle works on it: new title, notes, a field, a lower priority, then Focus
    app.call_with(Some(&kyle), Method::PATCH, &path,
        Some(json!({"title": "SIP: Banning disconnects", "body": "private notes", "priority": "soon",
                    "fields": {"zoho": [{"url": "https://desk.zoho.com/agent/o/d/tickets/details/9", "label": "secret ticket"}]}})),
        &[("x-stormcrow", "1"), ("if-match", "1")])
        .await
        .expect(StatusCode::OK);
    app.call(Some(&kyle), Method::POST, &format!("{path}/move"), Some(json!({"status": "focus"})))
        .await
        .expect(StatusCode::OK);

    let sent_view = app.call(Some(&liz), Method::GET, "/api/v1/submissions/sent", None).await;
    let item = &sent_view.json()[0];
    assert_eq!(item["status"], "focus", "the submitter sees where it is now");
    assert_eq!(item["title"], "Look at the SIP logs", "as submitted, not as edited");
    assert_eq!(item["body"], "Banning again");
    assert_eq!(item["priority"], "today", "the priority she chose, not his");
    assert_eq!(item["removed_at"], Value::Null);
    let allowed: BTreeSet<String> =
        ["id", "recipient", "title", "body", "priority", "status", "status_changed_at", "removed_at", "created_at"]
            .into_iter()
            .map(String::from)
            .collect();
    assert_eq!(keys(item), allowed, "the Sent view returns nothing else");
    assert_eq!(keys(&item["recipient"]), ["id", "name"].into_iter().map(String::from).collect());
    let raw = sent_view.text();
    for private in ["Banning disconnects", "private notes", "secret ticket", "soon"] {
        assert!(!raw.contains(private), "{private:?} leaked into the Sent view: {raw}");
    }

    // The submitter's own lists don't change, and she can't reach his task
    assert_eq!(app.call(Some(&liz), Method::GET, "/api/v1/tasks", None).await.json(), json!([]));
    app.call(Some(&liz), Method::GET, &path, None).await.expect(StatusCode::NOT_FOUND);

    // He deletes it; she sees that it was removed
    let current = app.call(Some(&kyle), Method::GET, &path, None).await.json();
    let version = current["version"].to_string();
    app.call_with(Some(&kyle), Method::DELETE, &path, None, &[("x-stormcrow", "1"), ("if-match", &version)])
        .await
        .expect(StatusCode::NO_CONTENT);
    let item = &app.call(Some(&liz), Method::GET, "/api/v1/submissions/sent", None).await.json()[0];
    assert!(item["removed_at"].is_string(), "{item}");
    assert_eq!(item["status"], "focus", "the last list it was on");

    // Kyle never sent anything
    assert_eq!(app.call(Some(&kyle), Method::GET, "/api/v1/submissions/sent", None).await.json(), json!([]));
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn submission_rules(pool: PgPool) {
    let app = TestApp::new(pool);
    let liz = app.user("Liz").await;
    let kyle = app.user("Kyle").await;

    app.call(Some(&liz), Method::POST, "/api/v1/submissions", Some(json!({"recipient_id": liz.id, "title": "me"})))
        .await
        .expect(StatusCode::BAD_REQUEST);
    app.call(
        Some(&liz),
        Method::POST,
        "/api/v1/submissions",
        Some(json!({"recipient_id": "00000000-0000-0000-0000-000000000000", "title": "nobody"})),
    )
    .await
    .expect(StatusCode::NOT_FOUND);

    let defaulted = app
        .call(
            Some(&liz),
            Method::POST,
            "/api/v1/submissions",
            Some(json!({"recipient_id": kyle.id, "title": "no priority"})),
        )
        .await
        .json();
    assert_eq!(defaulted["priority"], "whenever");

    // The unknown recipient and the default-priority send both counted toward the limit
    for _ in 2..stormcrow::api::submissions::SUBMISSIONS_PER_HOUR {
        app.call(
            Some(&liz),
            Method::POST,
            "/api/v1/submissions",
            Some(json!({"recipient_id": kyle.id, "title": "again"})),
        )
        .await
        .expect(StatusCode::CREATED);
    }
    app.call(
        Some(&liz),
        Method::POST,
        "/api/v1/submissions",
        Some(json!({"recipient_id": kyle.id, "title": "too many"})),
    )
    .await
    .expect(StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn rate_limits_are_shared_by_replicas(pool: PgPool) {
    // Two app instances on one database, as two containers would be
    let first = TestApp::new(pool.clone());
    let second = TestApp::new(pool);
    let liz = first.user("Liz").await;
    let kyle = first.user("Kyle").await;
    let limit = stormcrow::api::submissions::SUBMISSIONS_PER_HOUR;
    for n in 0..limit {
        let replica = if n % 2 == 0 { &first } else { &second };
        replica
            .call(Some(&liz), Method::POST, "/api/v1/submissions", Some(json!({"recipient_id": kyle.id, "title": "x"})))
            .await
            .expect(StatusCode::CREATED);
    }
    for replica in [&first, &second] {
        replica
            .call(Some(&liz), Method::POST, "/api/v1/submissions", Some(json!({"recipient_id": kyle.id, "title": "x"})))
            .await
            .expect(StatusCode::TOO_MANY_REQUESTS);
    }
    // A session made on one replica works on the other
    second.call(Some(&liz), Method::GET, "/api/v1/me", None).await.expect(StatusCode::OK);
}
