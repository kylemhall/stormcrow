//! Syncing Zoho Desk tickets and Projects tasks, against a fake Zoho that
//! answers the way the real APIs were seen to.

mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use common::{TestApp, User};
use serde_json::{Value, json};
use sqlx::PgPool;
use stormcrow::resolve::ZohoCredentials;

const AGENT: &str = "4000000000000001001";
const PORTAL: &str = "700000001";
const ME_ZPUID: &str = "5000000000000001001";

#[derive(Default)]
struct Zoho {
    tickets: Vec<Value>,
    tasks: Vec<Value>,
    fail_lists: bool,
    requests: u32,
}

type Fake = Arc<Mutex<Zoho>>;

async fn token() -> Json<Value> {
    Json(json!({"access_token": "at", "expires_in": 3600}))
}

async fn myinfo(State(fake): State<Fake>) -> Json<Value> {
    fake.lock().unwrap().requests += 1;
    Json(json!({"id": AGENT, "emailId": "kyle@bywatersolutions.com"}))
}

async fn list_tickets(State(fake): State<Fake>, Query(query): Query<HashMap<String, String>>) -> Response {
    let mut zoho = fake.lock().unwrap();
    zoho.requests += 1;
    if zoho.fail_lists {
        return (StatusCode::INTERNAL_SERVER_ERROR, "down").into_response();
    }
    assert_eq!(query["status"], "${OPEN},${ONHOLD}");
    let from: usize = query["from"].parse().unwrap();
    let limit: usize = query["limit"].parse().unwrap();
    let matching: Vec<Value> = zoho
        .tickets
        .iter()
        .filter(|t| t["assigneeId"] == query["assignee"].as_str() && t["statusType"] != "Closed")
        .skip(from.max(1) - 1)
        .take(limit)
        .cloned()
        .collect();
    if matching.is_empty() {
        return StatusCode::NO_CONTENT.into_response();
    }
    Json(json!({"data": matching})).into_response()
}

async fn one_ticket(State(fake): State<Fake>, Path(id): Path<String>) -> Response {
    let mut zoho = fake.lock().unwrap();
    zoho.requests += 1;
    match zoho.tickets.iter().find(|t| t["id"] == id.as_str()) {
        Some(ticket) => Json(ticket.clone()).into_response(),
        None => (StatusCode::NOT_FOUND, Json(json!({"errorCode": "URL_NOT_FOUND"}))).into_response(),
    }
}

async fn portals(State(fake): State<Fake>) -> Json<Value> {
    fake.lock().unwrap().requests += 1;
    Json(json!([{"id": PORTAL, "portal_name": "exampleportal",
                 "portal_url": "https://projects.zoho.com/portal/exampleportal"}]))
}

fn owner_filter(filter: &Value) -> Option<String> {
    filter["criteria"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["field_name"] == "owner")
        .map(|c| c["value"][0].as_str().unwrap().to_string())
}

async fn list_tasks(
    State(fake): State<Fake>,
    Path(portal): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let mut zoho = fake.lock().unwrap();
    zoho.requests += 1;
    assert_eq!(portal, PORTAL);
    if zoho.fail_lists {
        return (StatusCode::INTERNAL_SERVER_ERROR, "down").into_response();
    }
    let filter: Value = serde_json::from_str(&query["filter"]).unwrap();
    assert!(filter.to_string().contains("${ALL_OPEN}"));
    let owner = owner_filter(&filter);
    let page: usize = query["page"].parse().unwrap();
    let per_page: usize = query["per_page"].parse().unwrap();
    let matching: Vec<Value> = zoho
        .tasks
        .iter()
        .filter(|t| t["is_completed"] == false)
        .filter(|t| {
            owner.as_ref().is_none_or(|owner| {
                t["owners_and_work"]["owners"].as_array().unwrap().iter().any(|o| o["zpuid"] == owner.as_str())
            })
        })
        .cloned()
        .collect();
    let slice: Vec<Value> = matching.iter().skip((page - 1) * per_page).take(per_page).cloned().collect();
    let has_next_page = matching.len() > page * per_page;
    Json(json!({"tasks": slice, "page_info": {"page": page, "per_page": per_page, "has_next_page": has_next_page}}))
        .into_response()
}

async fn one_task(State(fake): State<Fake>, Path((_, _, id)): Path<(String, String, String)>) -> Response {
    let mut zoho = fake.lock().unwrap();
    zoho.requests += 1;
    match zoho.tasks.iter().find(|t| t["id"] == id.as_str()) {
        Some(task) => Json(task.clone()).into_response(),
        None => (StatusCode::NOT_FOUND, Json(json!({"error": {"code": 6404, "message": "Resource Not Found"}})))
            .into_response(),
    }
}

async fn start_zoho() -> (Fake, String) {
    let fake: Fake = Arc::default();
    let app = Router::new()
        .route("/oauth/v2/token", post(token))
        .route("/api/v1/myinfo", get(myinfo))
        .route("/api/v1/tickets", get(list_tickets))
        .route("/api/v1/tickets/{id}", get(one_ticket))
        .route("/api/v3/portals", get(portals))
        .route("/api/v3/portal/{portal}/tasks", get(list_tasks))
        .route("/api/v3/portal/{portal}/projects/{project}/tasks/{task}", get(one_task))
        .with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (fake, base)
}

fn ticket(id: &str, number: &str, subject: &str, priority: &str) -> Value {
    json!({"id": id, "ticketNumber": number, "subject": subject, "priority": priority, "statusType": "Open",
           "status": "Open", "assigneeId": AGENT,
           "webUrl": format!("https://help.bywatersolutions.com/support/bywatersolutions/ShowHomePage.do#Cases/dv/{id}")})
}

fn project_task(id: &str, name: &str, owner_zpuid: &str, owner_email: &str) -> Value {
    json!({"id": id, "prefix": format!("WR1-T{id}"), "name": name, "priority": "medium",
           "project": {"id": "5000000000000200001", "name": "Website refresh"},
           "tasklist": {"id": "5000000000000300001", "name": "Phase one"},
           "status": {"name": "Open", "is_closed_type": false}, "is_completed": false,
           "owners_and_work": {"owners": [{"zpuid": owner_zpuid, "email": owner_email}]}})
}

/// Saves credentials pointing at the fake, which the settings API would
/// refuse as not Zoho's, then turns syncing on.
async fn connect(app: &TestApp, user: &User, base: &str, desk: bool, projects: bool) {
    let credentials = ZohoCredentials {
        client_id: "id".into(),
        client_secret: "secret".into(),
        refresh_token: "refresh".into(),
        accounts_url: base.into(),
        desk_url: base.into(),
        projects_url: base.into(),
        ..Default::default()
    };
    let sealed = app.state.config.secret_box.seal(&serde_json::to_vec(&credentials).unwrap(), user.id.as_bytes());
    sqlx::query("INSERT INTO zoho_credentials (user_id, key_id, nonce, ciphertext) VALUES ($1, $2, $3, $4)")
        .bind(user.id)
        .bind(&sealed.key_id)
        .bind(&sealed.nonce)
        .bind(&sealed.ciphertext)
        .execute(&app.state.pool)
        .await
        .unwrap();
    app.call(Some(user), Method::PUT, "/api/v1/settings/zoho/sync", Some(json!({"desk": desk, "projects": projects})))
        .await
        .expect(StatusCode::OK);
}

/// Runs a sync now, as if the last one were long ago.
async fn sync(app: &TestApp, user: &User) -> Value {
    sqlx::query("UPDATE zoho_sync SET started_at = NULL WHERE user_id = $1")
        .bind(user.id)
        .execute(&app.state.pool)
        .await
        .unwrap();
    app.call(Some(user), Method::POST, "/api/v1/zoho/sync", None).await.expect(StatusCode::OK).json()
}

async fn tasks(app: &TestApp, user: &User) -> Vec<Value> {
    let list = app.call(Some(user), Method::GET, "/api/v1/tasks", None).await.expect(StatusCode::OK).json();
    list.as_array().unwrap().clone()
}

fn by_title<'a>(tasks: &'a [Value], title: &str) -> &'a Value {
    tasks.iter().find(|t| t["title"] == title).unwrap_or_else(|| panic!("no task {title:?} in {tasks:#?}"))
}

fn set(fake: &Fake, id: &str, key: &str, value: Value) {
    let mut guard = fake.lock().unwrap();
    let zoho = &mut *guard;
    let item = zoho.tickets.iter_mut().chain(zoho.tasks.iter_mut()).find(|t| t["id"] == id).unwrap();
    item[key] = value;
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn open_work_lands_in_the_inbox_once(pool: PgPool) {
    let app = TestApp::new(pool);
    let kyle = app.user("Kyle").await;
    let (fake, base) = start_zoho().await;
    {
        let mut zoho = fake.lock().unwrap();
        zoho.tickets = vec![
            ticket("101", "1001", "SIP holds", "High (outage)"),
            ticket("102", "1002", "Overdue notices", "Low (general inquiry)"),
            json!({"id": "103", "ticketNumber": "1", "subject": "Closed one", "statusType": "Closed", "assigneeId": AGENT}),
            json!({"id": "104", "ticketNumber": "2", "subject": "Someone else's", "statusType": "Open", "assigneeId": "9"}),
        ];
        zoho.tasks = vec![
            project_task("201", "Write the setup guide", ME_ZPUID, "kyle@bywatersolutions.com"),
            project_task("202", "Someone else's task", "5000000000000002001", "someone@example.com"),
        ];
        let mut done = project_task("203", "Finished", ME_ZPUID, "kyle@bywatersolutions.com");
        done["is_completed"] = json!(true);
        zoho.tasks.push(done);
    }
    connect(&app, &kyle, &base, true, true).await;

    let result = sync(&app, &kyle).await;
    assert_eq!(result["ran"], true);
    assert_eq!(result["created"], 3, "{result}");
    assert_eq!(result["last_error"], Value::Null);

    let list = tasks(&app, &kyle).await;
    assert_eq!(list.len(), 3);
    let sip = by_title(&list, "SIP holds");
    assert_eq!(sip["status"], "inbox");
    assert_eq!(sip["priority"], "this_week");
    assert_eq!(sip["fields"]["zoho"][0]["label"], "1001: SIP holds");
    assert!(sip["fields"]["zoho"][0]["url"].as_str().unwrap().ends_with("#Cases/dv/101"));
    assert_eq!(by_title(&list, "Overdue notices")["priority"], "whenever");
    let task = by_title(&list, "Write the setup guide");
    assert_eq!(task["priority"], "soon");
    assert_eq!(task["fields"]["zoho_task"][0]["label"], "WR1-T201: Write the setup guide (Website refresh)");
    assert_eq!(
        task["fields"]["zoho_task"][0]["url"],
        "https://projects.zoho.com/portal/exampleportal#taskdetail/5000000000000200001/5000000000000300001/201"
    );

    let fields = app.call(Some(&kyle), Method::GET, "/api/v1/fields", None).await.json();
    assert!(fields["fields"].as_array().unwrap().iter().any(|f| f["key"] == "zoho_task"), "the field was added");

    let learned: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT desk_agent_id, projects_zpuid FROM zoho_sync WHERE user_id = $1")
            .bind(kyle.id)
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert_eq!(learned, (Some(AGENT.into()), Some(ME_ZPUID.into())), "found by email among the task owners");

    let versions: Vec<Value> = list.iter().map(|t| t["version"].clone()).collect();
    let again = sync(&app, &kyle).await;
    assert_eq!((again["created"].clone(), again["updated"].clone()), (json!(0), json!(0)), "{again}");
    let list = tasks(&app, &kyle).await;
    assert_eq!(list.iter().map(|t| t["version"].clone()).collect::<Vec<_>>(), versions, "nothing was rewritten");
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn titles_follow_zoho_until_you_rename_them(pool: PgPool) {
    let app = TestApp::new(pool);
    let kyle = app.user("Kyle").await;
    let (fake, base) = start_zoho().await;
    fake.lock().unwrap().tickets = vec![ticket("101", "1", "First", "Low"), ticket("102", "2", "Second", "Low")];
    connect(&app, &kyle, &base, true, false).await;
    sync(&app, &kyle).await;

    let second = by_title(&tasks(&app, &kyle).await, "Second").clone();
    let path = format!("/api/v1/tasks/{}", second["id"].as_str().unwrap());
    let version = second["version"].to_string();
    app.call_with(
        Some(&kyle),
        Method::PATCH,
        &path,
        Some(json!({"title": "Mine now", "priority": "now"})),
        &[("x-stormcrow", "1"), ("If-Match", &version)],
    )
    .await
    .expect(StatusCode::OK);

    set(&fake, "101", "subject", json!("First, renamed"));
    set(&fake, "102", "subject", json!("Second, renamed"));
    let result = sync(&app, &kyle).await;
    assert_eq!(result["updated"], 2, "{result}");

    let list = tasks(&app, &kyle).await;
    let first = by_title(&list, "First, renamed");
    assert_eq!(first["fields"]["zoho"][0]["label"], "1: First, renamed");
    let mine = by_title(&list, "Mine now");
    assert_eq!(mine["priority"], "now", "the sync never touches priority after the first time");
    assert_eq!(mine["fields"]["zoho"][0]["label"], "2: Second, renamed", "the link label still follows Zoho");
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn closed_work_moves_to_done_and_comes_back_if_reopened(pool: PgPool) {
    let app = TestApp::new(pool);
    let kyle = app.user("Kyle").await;
    let (fake, base) = start_zoho().await;
    {
        let mut zoho = fake.lock().unwrap();
        zoho.tickets = vec![
            ticket("101", "1", "Will close", "Low"),
            ticket("102", "2", "Will be reassigned", "Low"),
            ticket("103", "3", "Will be deleted", "Low"),
        ];
        zoho.tasks = vec![project_task("201", "Will complete", ME_ZPUID, "kyle@bywatersolutions.com")];
    }
    connect(&app, &kyle, &base, true, true).await;
    sync(&app, &kyle).await;

    set(&fake, "101", "statusType", json!("Closed"));
    set(&fake, "102", "assigneeId", json!("9"));
    set(&fake, "201", "is_completed", json!(true));
    fake.lock().unwrap().tickets.retain(|t| t["id"] != "103");
    let result = sync(&app, &kyle).await;
    assert_eq!(result["closed"], 4, "{result}");

    let list = tasks(&app, &kyle).await;
    for (title, note) in [
        ("Will close", "1: Will close (closed in Zoho)"),
        ("Will be reassigned", "2: Will be reassigned (reassigned in Zoho)"),
        ("Will be deleted", "3: Will be deleted (deleted in Zoho)"),
    ] {
        let task = by_title(&list, title);
        assert_eq!(task["status"], "done", "{title}");
        assert_eq!(task["fields"]["zoho"][0]["label"], note);
    }
    let task = by_title(&list, "Will complete");
    assert_eq!(task["status"], "done");
    assert!(task["fields"]["zoho_task"][0]["label"].as_str().unwrap().ends_with("(completed in Zoho)"));

    let again = sync(&app, &kyle).await;
    assert_eq!(again["closed"], 0, "closing happens once: {again}");

    set(&fake, "101", "statusType", json!("Open"));
    sync(&app, &kyle).await;
    let task = by_title(&tasks(&app, &kyle).await, "Will close").clone();
    assert_eq!(task["status"], "inbox", "a reopened ticket comes back");
    assert_eq!(task["fields"]["zoho"][0]["label"], "1: Will close");
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn a_deleted_task_stays_deleted(pool: PgPool) {
    let app = TestApp::new(pool);
    let kyle = app.user("Kyle").await;
    let (fake, base) = start_zoho().await;
    fake.lock().unwrap().tickets = vec![ticket("101", "1", "Not for me", "Low")];
    connect(&app, &kyle, &base, true, false).await;
    sync(&app, &kyle).await;

    let task = tasks(&app, &kyle).await[0].clone();
    let path = format!("/api/v1/tasks/{}", task["id"].as_str().unwrap());
    let version = task["version"].to_string();
    app.call_with(Some(&kyle), Method::DELETE, &path, None, &[("x-stormcrow", "1"), ("If-Match", &version)])
        .await
        .expect(StatusCode::NO_CONTENT);

    let result = sync(&app, &kyle).await;
    assert_eq!(result["created"], 0, "{result}");
    assert!(tasks(&app, &kyle).await.is_empty());
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn a_failed_listing_closes_nothing(pool: PgPool) {
    let app = TestApp::new(pool);
    let kyle = app.user("Kyle").await;
    let (fake, base) = start_zoho().await;
    fake.lock().unwrap().tickets = vec![ticket("101", "1", "Still open", "Low")];
    connect(&app, &kyle, &base, true, false).await;
    sync(&app, &kyle).await;

    fake.lock().unwrap().fail_lists = true;
    let result = sync(&app, &kyle).await;
    assert!(result["last_error"].as_str().unwrap().contains("500"), "{result}");
    assert_eq!(tasks(&app, &kyle).await[0]["status"], "inbox");

    let settings = app.call(Some(&kyle), Method::GET, "/api/v1/settings/zoho", None).await.json();
    assert!(settings["last_error"].as_str().unwrap().contains("zoho desk"), "{settings}");

    fake.lock().unwrap().fail_lists = false;
    let result = sync(&app, &kyle).await;
    assert_eq!(result["last_error"], Value::Null, "a good sync clears the error");
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn syncs_are_spaced_out(pool: PgPool) {
    let app = TestApp::new(pool);
    let kyle = app.user("Kyle").await;
    let (fake, base) = start_zoho().await;
    connect(&app, &kyle, &base, true, false).await;

    let first = app.call(Some(&kyle), Method::POST, "/api/v1/zoho/sync", None).await.json();
    assert_eq!(first["ran"], true);
    let calls = fake.lock().unwrap().requests;
    let second = app.call(Some(&kyle), Method::POST, "/api/v1/zoho/sync", None).await.json();
    assert_eq!(second["ran"], false);
    assert_eq!(second["last_synced_at"], first["last_synced_at"]);
    let forced = app.call(Some(&kyle), Method::POST, "/api/v1/zoho/sync?force=true", None).await.json();
    assert_eq!(forced["ran"], false, "even Sync now waits 30 seconds");
    assert_eq!(fake.lock().unwrap().requests, calls, "Zoho was not called again");

    sqlx::query("UPDATE zoho_sync SET started_at = now() - interval '1 minute' WHERE user_id = $1")
        .bind(kyle.id)
        .execute(&app.state.pool)
        .await
        .unwrap();
    let forced = app.call(Some(&kyle), Method::POST, "/api/v1/zoho/sync?force=true", None).await.json();
    assert_eq!(forced["ran"], true);
    let normal = app.call(Some(&kyle), Method::POST, "/api/v1/zoho/sync", None).await.json();
    assert_eq!(normal["ran"], false);
}

#[sqlx::test(migrator = "stormcrow::web::MIGRATOR")]
async fn sync_is_off_until_switched_on_and_touches_only_your_lists(pool: PgPool) {
    let app = TestApp::new(pool);
    let kyle = app.user("Kyle").await;
    let nick = app.user("Nick").await;
    let (fake, base) = start_zoho().await;
    fake.lock().unwrap().tickets = vec![ticket("101", "1", "Kyle's ticket", "Low")];

    let off = app.call(Some(&kyle), Method::POST, "/api/v1/zoho/sync", None).await.json();
    assert_eq!(off["ran"], false, "nothing is synced before it is switched on");

    connect(&app, &kyle, &base, true, false).await;
    sync(&app, &kyle).await;
    assert_eq!(tasks(&app, &kyle).await.len(), 1);
    assert!(tasks(&app, &nick).await.is_empty());

    app.call(Some(&nick), Method::PUT, "/api/v1/settings/zoho/sync", Some(json!({"desk": true, "projects": true})))
        .await
        .expect(StatusCode::OK);
    let result = sync(&app, &nick).await;
    assert!(result["last_error"].as_str().unwrap().contains("credentials"), "{result}");
    assert!(tasks(&app, &nick).await.is_empty());

    let settings = app.call(Some(&kyle), Method::GET, "/api/v1/settings/zoho", None).await.json();
    assert_eq!((settings["desk_sync"].clone(), settings["projects_sync"].clone()), (json!(true), json!(false)));
    assert!(settings["last_synced_at"].is_string());
}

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
