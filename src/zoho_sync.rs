//! Brings each person's open Zoho Desk tickets and Zoho Projects tasks into
//! their lists, one way: nothing done in Stormcrow changes Zoho.
//!
//! A new item lands in the Inbox with a priority taken from Zoho. After that
//! the person owns the task: the sync only keeps its title and link current,
//! moves it to Done when the item is closed, completed or reassigned in Zoho,
//! and back to the Inbox if it reopens while still in Done. A task the person
//! deletes is never brought back.
//!
//! There is no timer. A client asks for a sync, and it runs only if the last
//! one for that person is old enough, so any number of tabs and replicas
//! between them call Zoho at most once per interval.

use std::collections::HashMap;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use sqlx::types::Json as SqlJson;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::api::links::load_zoho;
use crate::api::tasks::{
    MAX_TITLE_CHARS, NewTaskRow, check_task_limit, clean_title, insert_task, lock_user_lists, new_id, top_of_list,
};
use crate::app::SharedState;
use crate::error::{AppError, AppResult};
use crate::fields;
use crate::model::{FieldDef, FieldMap, FieldType, FieldValue, Priority, RESOLVER_ZOHO_DESK, ResolverSpec, Status};
use crate::resolve::{ResolveError, ZohoCredentials, ZohoService, upstream_json};

/// How long after one sync the next may run.
pub const SPACING: Duration = Duration::from_secs(5 * 60);
/// The same, when the person asks for a sync themselves.
pub const FORCED_SPACING: Duration = Duration::from_secs(30);

// Bounds the calls one sync makes, whatever Zoho sends back
const MAX_PAGES: usize = 20;
const MAX_LOOKUPS: usize = 50;
const DESK_PAGE: usize = 100;
const PROJECTS_PAGE: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Desk,
    Projects,
}

impl Source {
    fn as_str(self) -> &'static str {
        match self {
            Source::Desk => "desk",
            Source::Projects => "projects",
        }
    }
}

/// One open Zoho item assigned to the person, as the sync shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub external_id: String,
    pub title: String,
    /// Empty when Zoho gave no usable web address.
    pub url: String,
    pub label: String,
    pub priority: Priority,
    pub project_id: Option<String>,
}

/// Everything open and assigned to the person. Incomplete when a page
/// failed or there were more pages than one sync reads, in which case
/// nothing missing from it may be taken as closed.
#[derive(Debug, Default)]
pub struct Listing {
    pub items: Vec<Item>,
    pub complete: bool,
}

/// Why an item is no longer open for the person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gone {
    Closed,
    Reassigned,
    Deleted,
}

impl Gone {
    fn note(self, source: Source) -> &'static str {
        match (self, source) {
            (Gone::Closed, Source::Desk) => "closed in Zoho",
            (Gone::Closed, Source::Projects) => "completed in Zoho",
            (Gone::Reassigned, _) => "reassigned in Zoho",
            (Gone::Deleted, _) => "deleted in Zoho",
        }
    }
}

/// What a sync did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub created: u32,
    pub updated: u32,
    pub closed: u32,
}

impl Counts {
    fn add(&mut self, other: Counts) {
        self.created += other.created;
        self.updated += other.updated;
        self.closed += other.closed;
    }
}

#[derive(Debug)]
pub struct Outcome {
    pub ran: bool,
    pub counts: Counts,
    pub finished_at: Option<OffsetDateTime>,
    pub error: Option<String>,
}

/// What the sync has learned about the person's Zoho accounts, kept so later
/// syncs don't have to ask again.
#[derive(Debug, Default, sqlx::FromRow)]
struct Accounts {
    desk_agent_id: Option<String>,
    projects_portal_id: Option<String>,
    projects_portal_url: Option<String>,
    projects_zpuid: Option<String>,
}

/// Syncs the person's Zoho work if it is switched on and the last sync is
/// old enough.
pub async fn sync(state: &SharedState, user_id: Uuid, email: &str, force: bool) -> AppResult<Outcome> {
    let spacing = if force { FORCED_SPACING } else { SPACING };
    #[derive(sqlx::FromRow)]
    struct Claimed {
        desk_enabled: bool,
        projects_enabled: bool,
        #[sqlx(flatten)]
        accounts: Accounts,
    }
    let claimed: Option<Claimed> = sqlx::query_as(
        "UPDATE zoho_sync SET started_at = now()
          WHERE user_id = $1 AND (desk_enabled OR projects_enabled)
            AND (started_at IS NULL OR started_at < now() - make_interval(secs => $2))
          RETURNING desk_enabled, projects_enabled, desk_agent_id, projects_portal_id, projects_portal_url,
                    projects_zpuid",
    )
    .bind(user_id)
    .bind(spacing.as_secs_f64())
    .fetch_optional(&state.pool)
    .await?;
    let Some(Claimed { desk_enabled, projects_enabled, mut accounts }) = claimed else {
        let last: Option<(Option<OffsetDateTime>, Option<String>)> =
            sqlx::query_as("SELECT finished_at, last_error FROM zoho_sync WHERE user_id = $1")
                .bind(user_id)
                .fetch_optional(&state.pool)
                .await?;
        let (finished_at, error) = last.unwrap_or_default();
        return Ok(Outcome { ran: false, counts: Counts::default(), finished_at, error });
    };

    let mut counts = Counts::default();
    let mut errors = Vec::new();
    match load_zoho(state, user_id).await?.map(ZohoCredentials::with_defaults) {
        Some(credentials) if credentials.is_complete() => {
            if desk_enabled {
                match sync_desk(state, user_id, &credentials, &mut accounts).await {
                    Ok(done) => counts.add(done),
                    Err(e) => errors.push(e),
                }
            }
            if projects_enabled {
                match sync_projects(state, user_id, email, &credentials, &mut accounts).await {
                    Ok(done) => counts.add(done),
                    Err(e) => errors.push(e),
                }
            }
        }
        _ => errors.push("add your Zoho credentials to sync".to_string()),
    }

    let error = (!errors.is_empty()).then(|| errors.join("; "));
    let finished_at: OffsetDateTime = sqlx::query_scalar(
        "UPDATE zoho_sync SET finished_at = now(), last_error = $2, desk_agent_id = $3, projects_portal_id = $4,
                projects_portal_url = $5, projects_zpuid = $6
          WHERE user_id = $1
          RETURNING finished_at",
    )
    .bind(user_id)
    .bind(&error)
    .bind(&accounts.desk_agent_id)
    .bind(&accounts.projects_portal_id)
    .bind(&accounts.projects_portal_url)
    .bind(&accounts.projects_zpuid)
    .fetch_one(&state.pool)
    .await?;
    if let Some(error) = &error {
        tracing::warn!(user = %user_id, error, "zoho sync had problems");
    }
    tracing::info!(user = %user_id, created = counts.created, updated = counts.updated, closed = counts.closed,
        "zoho sync");
    Ok(Outcome { ran: true, counts, finished_at: Some(finished_at), error })
}

/// Words for the person about a failure to save what was synced. Only a
/// problem they can act on, such as a full list, is shown as it is; anything
/// else is logged.
fn problem(e: AppError) -> String {
    match e {
        AppError::BadRequest(message) => message,
        other => {
            tracing::error!(error = %other, "saving synced zoho work failed");
            "the synced tasks could not be saved; try again later".into()
        }
    }
}

async fn sync_desk(
    state: &SharedState,
    user_id: Uuid,
    credentials: &ZohoCredentials,
    accounts: &mut Accounts,
) -> Result<Counts, String> {
    let fetched = async {
        let agent = match &accounts.desk_agent_id {
            Some(agent) => agent.clone(),
            None => {
                let agent = desk_agent_id(state, credentials).await?;
                accounts.desk_agent_id = Some(agent.clone());
                agent
            }
        };
        let listing = list_desk(state, credentials, &agent).await?;
        Ok::<_, ResolveError>((agent, listing))
    };
    let (agent, listing) = fetched.await.map_err(|e| e.to_string())?;
    let gone = check_missing(state, user_id, Source::Desk, &listing, |item| {
        let agent = agent.clone();
        async move { check_desk(state, credentials, &agent, &item).await }
    })
    .await
    .map_err(|e| e.to_string())?;
    match apply(state, user_id, Source::Desk, &listing, &gone).await {
        Ok(counts) => Ok(counts),
        Err(e) => Err(problem(e)),
    }
}

async fn sync_projects(
    state: &SharedState,
    user_id: Uuid,
    email: &str,
    credentials: &ZohoCredentials,
    accounts: &mut Accounts,
) -> Result<Counts, String> {
    let fetched = async {
        let (portal_id, portal_url) = projects_portal(state, credentials, accounts).await?;
        accounts.projects_portal_id = Some(portal_id.clone());
        accounts.projects_portal_url = Some(portal_url.clone());
        let (zpuid, listing) =
            list_projects(state, credentials, &portal_id, &portal_url, accounts.projects_zpuid.as_deref(), email)
                .await?;
        accounts.projects_zpuid = zpuid.clone();
        Ok::<_, ResolveError>((portal_id, zpuid, listing))
    };
    let (portal_id, zpuid, listing) = fetched.await.map_err(|e| e.to_string())?;
    let gone = check_missing(state, user_id, Source::Projects, &listing, |item| {
        let (portal_id, zpuid) = (portal_id.clone(), zpuid.clone());
        async move { check_project_task(state, credentials, &portal_id, zpuid.as_deref(), &item).await }
    })
    .await
    .map_err(|e| e.to_string())?;
    match apply(state, user_id, Source::Projects, &listing, &gone).await {
        Ok(counts) => Ok(counts),
        Err(e) => Err(problem(e)),
    }
}

/// Asks Zoho about each synced item that was open last time and is missing
/// now. Only a complete listing is trusted to be missing something.
async fn check_missing<F, Fut>(
    state: &SharedState,
    user_id: Uuid,
    source: Source,
    listing: &Listing,
    check: F,
) -> Result<HashMap<String, Gone>, ResolveError>
where
    F: Fn(MissingItem) -> Fut,
    Fut: Future<Output = Result<Option<Gone>, ResolveError>>,
{
    let mut gone = HashMap::new();
    if !listing.complete {
        return Ok(gone);
    }
    let open: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT external_id, project_id FROM zoho_items WHERE user_id = $1 AND source = $2 AND open ORDER BY external_id",
    )
    .bind(user_id)
    .bind(source.as_str())
    .fetch_all(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!(error = %e, "reading synced zoho items failed");
        ResolveError::Upstream("the synced items could not be read; try again later".into())
    })?;
    let missing = open.into_iter().filter(|(id, _)| !listing.items.iter().any(|item| &item.external_id == id));
    for (external_id, project_id) in missing.take(MAX_LOOKUPS) {
        if let Some(why) = check(MissingItem { external_id: external_id.clone(), project_id }).await? {
            gone.insert(external_id, why);
        }
    }
    Ok(gone)
}

pub struct MissingItem {
    external_id: String,
    project_id: Option<String>,
}

fn is_zoho_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_digit())
}

/// Accepts an id Zoho sent as either a string or a number.
fn id_of(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if is_zoho_id(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn web_url(url: &str) -> String {
    if url.starts_with("https://") { url.to_string() } else { String::new() }
}

fn short_title(title: &str) -> String {
    let title: String = title.chars().take(MAX_TITLE_CHARS).collect();
    clean_title(&title).unwrap_or_else(|_| "Untitled".into())
}

// Zoho Desk

async fn desk_agent_id(state: &SharedState, credentials: &ZohoCredentials) -> Result<String, ResolveError> {
    let me: Value = state
        .zoho
        .get(credentials, ZohoService::Desk, "/api/v1/myinfo", &[])
        .await?
        .ok_or_else(|| ResolveError::Upstream("zoho desk: /api/v1/myinfo came back empty".into()))?;
    id_of(&me["id"]).ok_or_else(|| ResolveError::Upstream("zoho desk: /api/v1/myinfo has no agent id".into()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeskTicket {
    id: String,
    #[serde(default)]
    ticket_number: String,
    #[serde(default)]
    subject: String,
    #[serde(default)]
    priority: Option<String>,
    #[serde(default)]
    web_url: Option<String>,
}

#[derive(Deserialize)]
struct DeskPage {
    #[serde(default)]
    data: Vec<DeskTicket>,
}

/// Maps ByWater's Desk priorities, such as "High (outage)", by their first
/// word. Nothing from Zoho is ever filed as Now.
pub fn desk_priority(priority: &str) -> Priority {
    let priority = priority.trim().to_lowercase();
    if priority.starts_with("urgent") || priority.starts_with("time sensitive") || priority.contains("critical") {
        Priority::Today
    } else if priority.starts_with("high") {
        Priority::ThisWeek
    } else if priority.starts_with("medium") {
        Priority::Soon
    } else {
        Priority::Whenever
    }
}

fn desk_item(ticket: DeskTicket) -> Option<Item> {
    if !is_zoho_id(&ticket.id) {
        return None;
    }
    let subject = ticket.subject.trim();
    let label = if ticket.ticket_number.is_empty() {
        subject.to_string()
    } else {
        format!("{}: {subject}", ticket.ticket_number)
    };
    Some(Item {
        external_id: ticket.id,
        title: short_title(subject),
        url: web_url(ticket.web_url.as_deref().unwrap_or_default()),
        label,
        priority: desk_priority(ticket.priority.as_deref().unwrap_or_default()),
        project_id: None,
    })
}

/// Lists the agent's tickets in any open or on-hold status. Desk's status
/// filter matches status names, so the type macros are what catch custom
/// statuses such as "Awaiting Partner Reply" or "Scheduled".
async fn list_desk(state: &SharedState, credentials: &ZohoCredentials, agent: &str) -> Result<Listing, ResolveError> {
    let mut listing = Listing::default();
    for page in 0..MAX_PAGES {
        let from = (page * DESK_PAGE + 1).to_string();
        let limit = DESK_PAGE.to_string();
        let query = [
            ("assignee", agent),
            ("status", "${OPEN},${ONHOLD}"),
            ("from", from.as_str()),
            ("limit", limit.as_str()),
            ("fields", "id,ticketNumber,subject,priority,webUrl"),
        ];
        let Some(page) = state.zoho.get::<DeskPage>(credentials, ZohoService::Desk, "/api/v1/tickets", &query).await?
        else {
            listing.complete = true;
            break;
        };
        let full = page.data.len() >= DESK_PAGE;
        listing.items.extend(page.data.into_iter().filter_map(desk_item));
        if !full {
            listing.complete = true;
            break;
        }
    }
    Ok(listing)
}

async fn check_desk(
    state: &SharedState,
    credentials: &ZohoCredentials,
    agent: &str,
    item: &MissingItem,
) -> Result<Option<Gone>, ResolveError> {
    if !is_zoho_id(&item.external_id) {
        return Ok(Some(Gone::Deleted));
    }
    let path = format!("/api/v1/tickets/{}", item.external_id);
    let (status, body) = state.zoho.fetch(credentials, ZohoService::Desk, &path, &[]).await?;
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(Some(Gone::Deleted));
    }
    let Some(ticket) = upstream_json::<Value>(ZohoService::Desk, &path, status, &body)? else {
        return Ok(Some(Gone::Deleted));
    };
    Ok(desk_gone(&ticket, agent))
}

pub fn desk_gone(ticket: &Value, agent: &str) -> Option<Gone> {
    if ticket["isDeleted"] == true || ticket["isTrashed"] == true {
        Some(Gone::Deleted)
    } else if ticket["statusType"] == "Closed" {
        Some(Gone::Closed)
    } else if id_of(&ticket["assigneeId"]).as_deref() != Some(agent) {
        Some(Gone::Reassigned)
    } else {
        None
    }
}

// Zoho Projects

/// The portal to read: the one in the settings, or else the only one the
/// person belongs to. Its web address is needed to link to tasks.
async fn projects_portal(
    state: &SharedState,
    credentials: &ZohoCredentials,
    accounts: &Accounts,
) -> Result<(String, String), ResolveError> {
    let wanted = Some(credentials.portal_id.clone()).filter(|id| !id.is_empty());
    if let (Some(id), Some(url)) = (&accounts.projects_portal_id, &accounts.projects_portal_url)
        && wanted.as_ref().is_none_or(|wanted| wanted == id)
    {
        return Ok((id.clone(), url.clone()));
    }
    let answer: Value = state
        .zoho
        .get(credentials, ZohoService::Projects, "/api/v3/portals", &[])
        .await?
        .ok_or_else(|| ResolveError::Upstream("zoho projects: no portals".into()))?;
    let portals = portals_of(&answer, &credentials.projects_url);
    let chosen = match &wanted {
        Some(wanted) => portals.into_iter().find(|(id, _)| id == wanted),
        None if portals.len() == 1 => portals.into_iter().next(),
        None if portals.is_empty() => None,
        None => {
            let ids: Vec<&str> = portals.iter().map(|(id, _)| id.as_str()).collect();
            return Err(ResolveError::Upstream(format!(
                "zoho projects: you belong to several portals ({}); set the portal ID in Settings",
                ids.join(", ")
            )));
        }
    };
    chosen.ok_or_else(|| ResolveError::Upstream("zoho projects: that portal isn't one of yours".into()))
}

/// Reads portal ids and web addresses from a portals answer, which may be a
/// bare list or a list under "portals".
pub fn portals_of(answer: &Value, projects_url: &str) -> Vec<(String, String)> {
    let list = match answer {
        Value::Array(list) => list,
        other => match other.get("portals").or_else(|| other.get("result")) {
            Some(Value::Array(list)) => list,
            _ => return Vec::new(),
        },
    };
    list.iter()
        .filter_map(|portal| {
            let id = id_of(&portal["id"])?;
            let url = match portal["portal_url"].as_str() {
                Some(url) if url.starts_with("https://") => url.trim_end_matches('/').to_string(),
                _ => {
                    let name = portal["portal_name"].as_str().filter(|name| !name.is_empty())?;
                    format!("{}/portal/{name}", projects_url.trim_end_matches('/'))
                }
            };
            Some((id, url))
        })
        .collect()
}

#[derive(Deserialize, Default)]
struct Ref {
    #[serde(default)]
    id: Value,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct Owner {
    #[serde(default)]
    zpuid: Value,
    #[serde(default)]
    email: String,
}

#[derive(Deserialize, Default)]
struct OwnersAndWork {
    #[serde(default)]
    owners: Vec<Owner>,
}

#[derive(Deserialize, Default)]
struct TaskStatus {
    #[serde(default)]
    is_closed_type: bool,
}

#[derive(Deserialize)]
pub struct ProjectTask {
    id: Value,
    #[serde(default)]
    prefix: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    priority: String,
    #[serde(default)]
    project: Ref,
    #[serde(default)]
    tasklist: Ref,
    #[serde(default)]
    owners_and_work: OwnersAndWork,
    #[serde(default)]
    status: TaskStatus,
    #[serde(default)]
    is_completed: bool,
}

impl ProjectTask {
    fn owned_by(&self, zpuid: &str) -> bool {
        self.owners_and_work.owners.iter().any(|owner| id_of(&owner.zpuid).as_deref() == Some(zpuid))
    }

    fn is_open(&self) -> bool {
        !self.is_completed && !self.status.is_closed_type
    }
}

#[derive(Deserialize)]
struct TasksPage {
    #[serde(default)]
    tasks: Vec<ProjectTask>,
    #[serde(default)]
    page_info: PageInfo,
}

#[derive(Deserialize, Default)]
struct PageInfo {
    #[serde(default)]
    has_next_page: bool,
}

pub fn projects_priority(priority: &str) -> Priority {
    match priority.trim().to_lowercase().as_str() {
        "high" => Priority::ThisWeek,
        "medium" => Priority::Soon,
        _ => Priority::Whenever,
    }
}

fn project_item(task: &ProjectTask, portal_url: &str) -> Option<Item> {
    let id = id_of(&task.id)?;
    let project_id = id_of(&task.project.id)?;
    let name = task.name.trim();
    let mut label = if task.prefix.is_empty() { name.to_string() } else { format!("{}: {name}", task.prefix) };
    if !task.project.name.is_empty() {
        label = format!("{label} ({})", task.project.name.trim());
    }
    let url = match id_of(&task.tasklist.id) {
        Some(tasklist_id) => web_url(&format!("{portal_url}#taskdetail/{project_id}/{tasklist_id}/{id}")),
        None => String::new(),
    };
    Some(Item {
        external_id: id,
        title: short_title(name),
        url,
        label,
        priority: projects_priority(&task.priority),
        project_id: Some(project_id),
    })
}

/// Lists the person's open tasks across the portal. Projects filters tasks
/// by its own user id, which the API offers no direct way to look up, so the
/// first sync reads every open task once and finds the person among the
/// owners by email.
async fn list_projects(
    state: &SharedState,
    credentials: &ZohoCredentials,
    portal_id: &str,
    portal_url: &str,
    zpuid: Option<&str>,
    email: &str,
) -> Result<(Option<String>, Listing), ResolveError> {
    let open = json!({"field_name": "status", "criteria_condition": "is", "value": ["${ALL_OPEN}"]});
    let filter = match zpuid {
        Some(zpuid) => json!({
            "criteria": [{"field_name": "owner", "criteria_condition": "is", "value": [zpuid]}, open],
            "pattern": "1 AND 2",
        }),
        None => json!({"criteria": [open], "pattern": "1"}),
    }
    .to_string();
    let path = format!("/api/v3/portal/{portal_id}/tasks");
    let per_page = PROJECTS_PAGE.to_string();
    let mut zpuid = zpuid.map(String::from);
    let mut tasks = Vec::new();
    let mut complete = false;
    for page in 1..=MAX_PAGES {
        let page = page.to_string();
        let query = [("filter", filter.as_str()), ("page", page.as_str()), ("per_page", per_page.as_str())];
        let Some(answer) = state.zoho.get::<TasksPage>(credentials, ZohoService::Projects, &path, &query).await? else {
            complete = true;
            break;
        };
        if zpuid.is_none() {
            zpuid = answer
                .tasks
                .iter()
                .flat_map(|task| &task.owners_and_work.owners)
                .find(|owner| owner.email.eq_ignore_ascii_case(email))
                .and_then(|owner| id_of(&owner.zpuid));
        }
        let more = answer.page_info.has_next_page;
        tasks.extend(answer.tasks);
        if !more {
            complete = true;
            break;
        }
    }
    let items = match &zpuid {
        Some(zpuid) => tasks
            .iter()
            .filter(|task| task.is_open() && task.owned_by(zpuid))
            .filter_map(|task| project_item(task, portal_url))
            .collect(),
        None => Vec::new(),
    };
    Ok((zpuid, Listing { items, complete }))
}

async fn check_project_task(
    state: &SharedState,
    credentials: &ZohoCredentials,
    portal_id: &str,
    zpuid: Option<&str>,
    item: &MissingItem,
) -> Result<Option<Gone>, ResolveError> {
    let Some(project_id) = item.project_id.as_deref().filter(|id| is_zoho_id(id)) else {
        return Ok(Some(Gone::Deleted));
    };
    if !is_zoho_id(&item.external_id) {
        return Ok(Some(Gone::Deleted));
    }
    let path = format!("/api/v3/portal/{portal_id}/projects/{project_id}/tasks/{}", item.external_id);
    let (status, body) = state.zoho.fetch(credentials, ZohoService::Projects, &path, &[]).await?;
    // Projects answers a missing task with its own code 6404
    let not_found = serde_json::from_slice::<Value>(&body).is_ok_and(|v| v["error"]["code"] == 6404);
    if status == reqwest::StatusCode::NOT_FOUND || not_found {
        return Ok(Some(Gone::Deleted));
    }
    let Some(answer) = upstream_json::<Value>(ZohoService::Projects, &path, status, &body)? else {
        return Ok(Some(Gone::Deleted));
    };
    // The task may come back on its own or as the only one in a list
    let task = match answer.get("tasks").and_then(|tasks| tasks.get(0)) {
        Some(task) => task.clone(),
        None => answer,
    };
    let task: ProjectTask =
        serde_json::from_value(task).map_err(|e| ResolveError::Upstream(format!("zoho projects: GET {path}: {e}")))?;
    Ok(project_task_gone(&task, zpuid))
}

fn project_task_gone(task: &ProjectTask, zpuid: Option<&str>) -> Option<Gone> {
    if !task.is_open() {
        Some(Gone::Closed)
    } else if zpuid.is_some_and(|zpuid| !task.owned_by(zpuid)) {
        Some(Gone::Reassigned)
    } else {
        None
    }
}

// Reconciling with the person's lists

/// Finds the link field the sync fills for a source, adding it to the
/// person's fields if they have none. Desk uses whichever link field labels
/// Zoho tickets; Projects uses a "zoho_task" link field.
pub fn link_field(defs: &mut Vec<FieldDef>, source: Source) -> String {
    let existing = defs.iter().find(|def| {
        def.kind == FieldType::Link
            && match source {
                Source::Desk => def.resolver.as_ref().is_some_and(|r| r.kind == RESOLVER_ZOHO_DESK),
                Source::Projects => def.key == "zoho_task",
            }
    });
    if let Some(def) = existing {
        return def.key.clone();
    }
    let (base, label, resolver) = match source {
        Source::Desk => {
            ("zoho", "Zoho ticket", Some(ResolverSpec { kind: RESOLVER_ZOHO_DESK.into(), ..Default::default() }))
        }
        Source::Projects => ("zoho_task", "Zoho task", None),
    };
    let key = (1..)
        .map(|n| if n == 1 { base.to_string() } else { format!("{base}_{n}") })
        .find(|key| !defs.iter().any(|def| &def.key == key))
        .unwrap_or_default();
    defs.push(FieldDef { key: key.clone(), label: label.into(), kind: FieldType::Link, repeatable: true, resolver });
    key
}

#[derive(sqlx::FromRow)]
struct ItemRow {
    external_id: String,
    task_id: Option<String>,
    open: bool,
    title: String,
    url: String,
}

#[derive(sqlx::FromRow)]
struct TaskState {
    title: String,
    status: Status,
    fields: SqlJson<FieldMap>,
}

/// Finds the link the sync added to a task by its last known URL. A link
/// the person removed is not put back.
fn synced_link<'a>(fields: &'a mut FieldMap, url: &str) -> Option<&'a mut FieldValue> {
    if url.is_empty() {
        return None;
    }
    fields.values_mut().flatten().find(|value| value.url == url)
}

async fn apply(
    state: &SharedState,
    user_id: Uuid,
    source: Source,
    listing: &Listing,
    gone: &HashMap<String, Gone>,
) -> AppResult<Counts> {
    let mut counts = Counts::default();
    let mut tx = state.pool.begin().await?;
    lock_user_lists(&mut tx, user_id).await?;
    let key = ensure_link_field(&mut tx, user_id, source).await?;

    let rows: Vec<ItemRow> = sqlx::query_as(
        "SELECT external_id, task_id, open, title, url FROM zoho_items WHERE user_id = $1 AND source = $2",
    )
    .bind(user_id)
    .bind(source.as_str())
    .fetch_all(&mut *tx)
    .await?;
    let rows: HashMap<String, ItemRow> = rows.into_iter().map(|row| (row.external_id.clone(), row)).collect();

    for item in &listing.items {
        match rows.get(&item.external_id) {
            None => {
                create(&mut tx, user_id, source, &key, item).await?;
                counts.created += 1;
            }
            Some(row) => {
                if let Some(task_id) = &row.task_id
                    && refresh(&mut tx, user_id, task_id, row, item).await?
                {
                    counts.updated += 1;
                }
                if !row.open || row.title != item.title || row.url != item.url {
                    sqlx::query(
                        "UPDATE zoho_items SET open = true, title = $4, url = $5, project_id = $6
                          WHERE user_id = $1 AND source = $2 AND external_id = $3",
                    )
                    .bind(user_id)
                    .bind(source.as_str())
                    .bind(&item.external_id)
                    .bind(&item.title)
                    .bind(&item.url)
                    .bind(&item.project_id)
                    .execute(&mut *tx)
                    .await?;
                }
            }
        }
    }

    for (external_id, why) in gone {
        let Some(row) = rows.get(external_id).filter(|row| row.open) else {
            continue;
        };
        if let Some(task_id) = &row.task_id
            && close(&mut tx, user_id, source, task_id, row, *why).await?
        {
            counts.closed += 1;
        }
        sqlx::query("UPDATE zoho_items SET open = false WHERE user_id = $1 AND source = $2 AND external_id = $3")
            .bind(user_id)
            .bind(source.as_str())
            .bind(external_id)
            .execute(&mut *tx)
            .await?;
    }

    if counts.created > 0 {
        check_task_limit(&mut tx, user_id).await?;
    }
    tx.commit().await?;
    let label = match source {
        Source::Desk => "zoho_desk",
        Source::Projects => "zoho_projects",
    };
    metrics::counter!("stormcrow_tasks_created_total", "source" => label).increment(counts.created as u64);
    Ok(counts)
}

async fn ensure_link_field(conn: &mut PgConnection, user_id: Uuid, source: Source) -> AppResult<String> {
    let SqlJson(mut defs): SqlJson<Vec<FieldDef>> =
        sqlx::query_scalar("SELECT field_defs FROM users WHERE id = $1 FOR UPDATE")
            .bind(user_id)
            .fetch_one(&mut *conn)
            .await?;
    let before = defs.len();
    let key = link_field(&mut defs, source);
    if defs.len() != before {
        fields::validate(&defs).map_err(|e| AppError::BadRequest(e.0))?;
        sqlx::query("UPDATE users SET field_defs = $2, field_defs_version = field_defs_version + 1 WHERE id = $1")
            .bind(user_id)
            .bind(SqlJson(&defs))
            .execute(&mut *conn)
            .await?;
    }
    Ok(key)
}

async fn create(conn: &mut PgConnection, user_id: Uuid, source: Source, key: &str, item: &Item) -> AppResult<()> {
    let id = new_id();
    let mut task = NewTaskRow::new(id.clone(), item.title.clone(), Status::Inbox);
    task.priority = item.priority;
    if !item.url.is_empty() {
        task.fields.insert(key.into(), vec![FieldValue::link(&item.url, &item.label)]);
    }
    insert_task(&mut *conn, user_id, task).await?;
    sqlx::query(
        "INSERT INTO zoho_items (user_id, source, external_id, task_id, open, title, url, project_id)
         VALUES ($1, $2, $3, $4, true, $5, $6, $7)",
    )
    .bind(user_id)
    .bind(source.as_str())
    .bind(&item.external_id)
    .bind(&id)
    .bind(&item.title)
    .bind(&item.url)
    .bind(&item.project_id)
    .execute(conn)
    .await?;
    Ok(())
}

async fn load_task(conn: &mut PgConnection, user_id: Uuid, task_id: &str) -> sqlx::Result<Option<TaskState>> {
    sqlx::query_as("SELECT title, status, fields FROM tasks WHERE user_id = $1 AND id = $2 FOR UPDATE")
        .bind(user_id)
        .bind(task_id)
        .fetch_optional(conn)
        .await
}

/// Brings a synced task up to date with Zoho. Returns whether it changed.
async fn refresh(conn: &mut PgConnection, user_id: Uuid, task_id: &str, row: &ItemRow, item: &Item) -> AppResult<bool> {
    let Some(task) = load_task(&mut *conn, user_id, task_id).await? else {
        return Ok(false);
    };
    // A title the person changed is theirs to keep
    let title = if task.title == row.title { item.title.clone() } else { task.title.clone() };
    let mut fields = task.fields.0.clone();
    if !item.url.is_empty()
        && let Some(link) = synced_link(&mut fields, &row.url)
    {
        link.url = item.url.clone();
        link.label = item.label.clone();
    }
    let reopened = !row.open && task.status == Status::Done;
    if title == task.title && fields == task.fields.0 && !reopened {
        return Ok(false);
    }
    let status = if reopened { Status::Inbox } else { task.status };
    let order = if reopened { Some(top_of_list(&mut *conn, user_id, Status::Inbox).await?) } else { None };
    update(conn, user_id, task_id, &title, &fields, status, order).await?;
    Ok(true)
}

/// Notes on a synced task why it is no longer open in Zoho, and moves it to
/// Done. Returns whether it changed.
async fn close(
    conn: &mut PgConnection,
    user_id: Uuid,
    source: Source,
    task_id: &str,
    row: &ItemRow,
    why: Gone,
) -> AppResult<bool> {
    let Some(task) = load_task(&mut *conn, user_id, task_id).await? else {
        return Ok(false);
    };
    let mut fields = task.fields.0.clone();
    if let Some(value) = synced_link(&mut fields, &row.url) {
        let note = format!(" ({})", why.note(source));
        if !value.label.ends_with(&note) {
            value.label.push_str(&note);
        }
    }
    let done = task.status == Status::Done;
    if done && fields == task.fields.0 {
        return Ok(false);
    }
    let order = if done { None } else { Some(top_of_list(&mut *conn, user_id, Status::Done).await?) };
    update(conn, user_id, task_id, &task.title, &fields, Status::Done, order).await?;
    Ok(true)
}

async fn update(
    conn: &mut PgConnection,
    user_id: Uuid,
    task_id: &str,
    title: &str,
    fields: &FieldMap,
    status: Status,
    order: Option<i64>,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE tasks SET title = $3, fields = $4, status = $5, sort_order = coalesce($6, sort_order),
                version = version + 1, updated_at = now()
          WHERE user_id = $1 AND id = $2",
    )
    .bind(user_id)
    .bind(task_id)
    .bind(title)
    .bind(SqlJson(fields))
    .bind(status)
    .bind(order)
    .execute(conn)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desk_priorities() {
        assert_eq!(desk_priority("Low (general inquiry)"), Priority::Whenever);
        assert_eq!(desk_priority("Medium (workflow blocker)"), Priority::Soon);
        assert_eq!(desk_priority("High (outage)"), Priority::ThisWeek);
        assert_eq!(desk_priority("Time sensitive (critical request)"), Priority::Today);
        assert_eq!(desk_priority("Urgent"), Priority::Today);
        assert_eq!(desk_priority(""), Priority::Whenever);
        assert_eq!(projects_priority("high"), Priority::ThisWeek);
        assert_eq!(projects_priority("medium"), Priority::Soon);
        assert_eq!(projects_priority("none"), Priority::Whenever);
    }

    #[test]
    fn why_a_ticket_is_gone() {
        let ticket = |status: &str, assignee: &str| json!({"statusType": status, "assigneeId": assignee});
        assert_eq!(desk_gone(&ticket("Open", "1"), "1"), None);
        assert_eq!(desk_gone(&ticket("On Hold", "1"), "1"), None);
        assert_eq!(desk_gone(&ticket("Closed", "1"), "1"), Some(Gone::Closed));
        assert_eq!(desk_gone(&ticket("Open", "2"), "1"), Some(Gone::Reassigned));
        assert_eq!(desk_gone(&json!({"statusType": "Open", "assigneeId": null}), "1"), Some(Gone::Reassigned));
        assert_eq!(
            desk_gone(&json!({"statusType": "Open", "assigneeId": "1", "isTrashed": true}), "1"),
            Some(Gone::Deleted)
        );
    }

    #[test]
    fn portals_in_either_shape() {
        let portal = json!({"id": "700000001", "portal_name": "exampleportal",
                            "portal_url": "https://projects.zoho.com/portal/exampleportal"});
        let want = vec![("700000001".to_string(), "https://projects.zoho.com/portal/exampleportal".to_string())];
        assert_eq!(portals_of(&json!([portal]), "https://projects.zoho.com"), want);
        assert_eq!(portals_of(&json!({"portals": [portal]}), "https://projects.zoho.com"), want);
        let bare = json!([{"id": 700000001_u64, "portal_name": "exampleportal"}]);
        assert_eq!(portals_of(&bare, "https://projects.zoho.com/"), want);
        let unsafe_url = json!([{"id": "1", "portal_url": "javascript:alert(1)", "portal_name": "x"}]);
        assert_eq!(portals_of(&unsafe_url, "https://projects.zoho.com")[0].1, "https://projects.zoho.com/portal/x");
    }

    #[test]
    fn link_fields_are_found_or_added() {
        let mut defs = fields::defaults();
        assert_eq!(link_field(&mut defs, Source::Desk), "zoho");
        assert_eq!(defs.len(), 3, "the default Zoho ticket field is used");
        assert_eq!(link_field(&mut defs, Source::Projects), "zoho_task");
        assert_eq!(defs.len(), 4);
        assert_eq!(link_field(&mut defs, Source::Projects), "zoho_task", "added once");

        let mut defs = vec![FieldDef::text("zoho")];
        assert_eq!(link_field(&mut defs, Source::Desk), "zoho_2", "a text field named zoho is left alone");
        fields::validate(&defs).unwrap();
    }

    #[test]
    fn ticket_items() {
        let ticket = DeskTicket {
            id: "4000000000000040001".into(),
            ticket_number: "1001".into(),
            subject: " SIP holds ".into(),
            priority: Some("High (outage)".into()),
            web_url: Some(
                "https://help.bywatersolutions.com/support/bywatersolutions/ShowHomePage.do#Cases/dv/1".into(),
            ),
        };
        let item = desk_item(ticket).unwrap();
        assert_eq!(item.title, "SIP holds");
        assert_eq!(item.label, "1001: SIP holds");
        assert_eq!(item.priority, Priority::ThisWeek);
        let odd = DeskTicket {
            id: "../1".into(),
            ticket_number: String::new(),
            subject: String::new(),
            priority: None,
            web_url: None,
        };
        assert!(desk_item(odd).is_none(), "ids go into paths, so only digits are accepted");
        let no_link = DeskTicket {
            id: "1".into(),
            ticket_number: "2".into(),
            subject: "x".repeat(MAX_TITLE_CHARS + 10),
            priority: None,
            web_url: Some("javascript:alert(1)".into()),
        };
        let item = desk_item(no_link).unwrap();
        assert_eq!(item.url, "");
        assert_eq!(item.title.chars().count(), MAX_TITLE_CHARS);
    }
}
