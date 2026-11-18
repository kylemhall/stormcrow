mod common;

use std::io::{Cursor, Read};

use axum::http::{Method, StatusCode};
use common::{TestApp, multipart_zip, zip_of};
use serde_json::json;
use sqlx::PgPool;

const FIELDS_YAML: &str = "fields:
  - key: zoho
    label: Zoho ticket
    type: link
    repeatable: true
    resolver: { type: zoho_desk }
  - key: pr
    label: Pull request
    type: link
    repeatable: false
";

const TASK: &str = r#"---
id: 01J9Q0E3K5VZ2W4M8N6P7R9S1T
title: 'Fix: cataloguing search'
status: focus
order: 3000
created: "2026-09-10T14:03:11Z"
updated: "2026-09-10T15:20:00Z"
zoho:
  - url: https://desk.zoho.com/agent/o/d/tickets/details/123
    label: "218444: Cataloguing search returns no results"
pr:
  url: https://github.com/x/y/pull/1
  label: PR 1
tags: [koha, search]
reviewed: true
---
Steps so far:

- reproduced on **staging**
"#;

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn import_the_old_data_folder_and_export_it_again(pool: PgPool) {
    let app = TestApp::new(pool);
    let kyle = app.user("Kyle").await;
    let folder = zip_of(&[
        ("gtd/fields.yaml", FIELDS_YAML),
        ("gtd/tasks/01J9Q0E3K5VZ2W4M8N6P7R9S1T.md", TASK),
        ("gtd/tasks/Dropped in by hand.md", "Just a note\n"),
        ("gtd/tasks/broken.md", "---\ntitle: never closed\n"),
    ]);

    let summary = app.send(multipart_zip(&kyle, folder.clone())).await;
    summary.expect(StatusCode::OK);
    let summary = summary.json();
    assert_eq!(summary["created"], 2);
    assert_eq!(summary["skipped"], 0);
    assert_eq!(summary["fields_added"], json!(["pr"]), "zoho already existed");
    assert_eq!(summary["problems"][0]["file"], "broken.md");

    let again = app.send(multipart_zip(&kyle, folder)).await.json();
    assert_eq!(again["created"], 0, "importing twice creates no duplicates");
    assert_eq!(again["skipped"], 2);
    assert_eq!(again["fields_added"], json!([]));

    let task = app.call(Some(&kyle), Method::GET, "/api/v1/tasks/01J9Q0E3K5VZ2W4M8N6P7R9S1T", None).await.json();
    assert_eq!(task["title"], "Fix: cataloguing search");
    assert_eq!(task["status"], "focus");
    assert_eq!(task["order"], 3000);
    assert_eq!(task["created_at"], "2026-09-10T14:03:11Z");
    assert_eq!(task["fields"]["pr"][0]["label"], "PR 1");
    assert_eq!(task["extra"], json!({"tags": ["koha", "search"], "reviewed": true}));
    let note = app.call(Some(&kyle), Method::GET, "/api/v1/tasks/Dropped%20in%20by%20hand", None).await.json();
    assert_eq!(note["title"], "Dropped in by hand");
    assert_eq!(note["body"], "Just a note");

    let export = app.call(Some(&kyle), Method::GET, "/api/v1/export", None).await;
    export.expect(StatusCode::OK);
    assert!(export.headers["content-disposition"].to_str().unwrap().contains("stormcrow-export-"));
    let mut archive = zip::ZipArchive::new(Cursor::new(export.bytes.clone())).unwrap();
    let mut names: Vec<String> = archive.file_names().map(|name| name.unwrap().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["fields.yaml", "tasks/01J9Q0E3K5VZ2W4M8N6P7R9S1T.md", "tasks/Dropped in by hand.md"]);
    let mut exported = String::new();
    archive.by_name("tasks/01J9Q0E3K5VZ2W4M8N6P7R9S1T.md").unwrap().read_to_string(&mut exported).unwrap();
    for needle in [
        "title: \"Fix: cataloguing search\"",
        "status: focus",
        "priority: whenever",
        "reviewed: true",
        "- koha",
        "Steps so far:",
    ] {
        assert!(exported.contains(needle), "{needle:?} missing from:\n{exported}");
    }

    // The export imports cleanly into a different account, keeping unknown keys
    let liz = app.user("Liz").await;
    let summary = app.send(multipart_zip(&liz, export.bytes)).await.json();
    assert_eq!(summary["created"], 2);
    let copy = app.call(Some(&liz), Method::GET, "/api/v1/tasks/01J9Q0E3K5VZ2W4M8N6P7R9S1T", None).await.json();
    assert_eq!(copy["extra"], task["extra"]);
    assert_eq!(copy["fields"], task["fields"]);
    assert_eq!(copy["created_at"], task["created_at"]);
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn import_rejects_junk(pool: PgPool) {
    let app = TestApp::new(pool);
    let kyle = app.user("Kyle").await;
    app.send(multipart_zip(&kyle, b"not a zip".to_vec())).await.expect(StatusCode::BAD_REQUEST);
    let bad_fields = zip_of(&[("fields.yaml", "fields:\n  - key: title\n    type: text\n")]);
    app.send(multipart_zip(&kyle, bad_fields)).await.expect(StatusCode::BAD_REQUEST);
    assert_eq!(app.call(Some(&kyle), Method::GET, "/api/v1/tasks", None).await.json(), json!([]));
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn import_refuses_links_that_could_run_script(pool: PgPool) {
    let app = TestApp::new(pool);
    let kyle = app.user("Kyle").await;
    let zip = zip_of(&[
        ("tasks/bad.md", "---\ntitle: Bad\nzoho:\n  - url: javascript:alert(1)\n    label: Click me\n---\n"),
        ("tasks/good.md", "---\ntitle: Good\nzoho:\n  - url: https://desk.zoho.com/x\n    label: Fine\n---\n"),
    ]);
    let summary = app.send(multipart_zip(&kyle, zip)).await;
    summary.expect(StatusCode::OK);
    let summary = summary.json();
    assert_eq!(summary["created"], 1);
    assert_eq!(summary["problems"][0]["file"], "bad.md");
    assert!(summary["problems"][0]["error"].as_str().unwrap().contains("not an http, https or mailto link"));
    let tasks = app.call(Some(&kyle), Method::GET, "/api/v1/tasks", None).await.json();
    assert_eq!(tasks.as_array().unwrap().len(), 1);
    assert_eq!(tasks[0]["title"], "Good");
}
