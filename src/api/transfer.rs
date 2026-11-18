//! Import and export in the markdown format the original app kept on disk:
//! fields.yaml plus one markdown file per task.

use std::io::{Cursor, Read, Write};

use axum::Json;
use axum::extract::{Multipart, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use sqlx::AssertSqlSafe;
use sqlx::types::Json as SqlJson;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;
use zip::write::SimpleFileOptions;

use crate::api::field_defs;
use crate::api::tasks::{
    NewTaskRow, TASK_SELECT, Task, TaskRow, check_task_limit, clean_body, clean_title, insert_task, lock_user_lists,
};
use crate::app::SharedState;
use crate::auth::CurrentUser;
use crate::error::{AppError, AppResult, ErrorBody};
use crate::fields;
use crate::model::FieldDef;
use crate::taskfile::{self, TaskFile, check_links, compact_fields};

pub const MAX_UPLOAD_BYTES: usize = 25 * 1024 * 1024;
/// Each import holds its upload and the unpacked files in memory, so only
/// this many run at once in a replica; the rest wait their turn.
pub const MAX_CONCURRENT_IMPORTS: usize = 2;
const MAX_ENTRIES: usize = 10_000;
const MAX_UNPACKED_BYTES: u64 = 100 * 1024 * 1024;

fn rfc3339(when: OffsetDateTime) -> String {
    when.format(&Rfc3339).expect("timestamps from the database format as RFC 3339")
}

fn task_file(task: Task) -> TaskFile {
    TaskFile {
        id: task.id,
        conflict: false,
        title: task.title,
        status: task.status,
        priority: task.priority,
        priority_set: rfc3339(task.priority_set_at),
        order: task.order,
        created: rfc3339(task.created_at),
        updated: rfc3339(task.updated_at),
        fields: task.fields,
        extra: task.extra,
        body: task.body,
    }
}

/// Downloads all your tasks as a zip of markdown files plus fields.yaml.
#[utoipa::path(get, path = "/export", tag = "transfer", security(("session" = [])),
    responses((status = 200, content_type = "application/zip", description = "A zip of fields.yaml and tasks/*.md")))]
pub async fn export(State(state): State<SharedState>, user: CurrentUser) -> AppResult<Response> {
    let defs = field_defs::load(&state.pool, user.id).await?;
    let rows: Vec<TaskRow> = sqlx::query_as(AssertSqlSafe(format!("{TASK_SELECT} WHERE t.user_id = $1 ORDER BY t.id")))
        .bind(user.id)
        .fetch_all(&state.pool)
        .await?;
    let files: Vec<(String, String)> = rows
        .into_iter()
        .map(|row| {
            let file = task_file(Task::from(row));
            (format!("tasks/{}.md", file.id), taskfile::format(&file, &defs))
        })
        .collect();
    let fields_yaml = fields::format(&defs);

    let zip = tokio::task::spawn_blocking(move || -> zip::result::ZipResult<Vec<u8>> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        writer.start_file(fields::FILE_NAME, options)?;
        writer.write_all(fields_yaml.as_bytes())?;
        for (name, contents) in files {
            writer.start_file(name, options)?;
            writer.write_all(contents.as_bytes())?;
        }
        Ok(writer.finish()?.into_inner())
    })
    .await
    .map_err(anyhow::Error::from)?
    .map_err(anyhow::Error::from)?;

    let date = OffsetDateTime::now_utc().date();
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"stormcrow-export-{date}.zip\"")),
        ],
        zip,
    )
        .into_response())
}

#[derive(Serialize, ToSchema)]
pub struct ImportProblem {
    file: String,
    error: String,
}

#[derive(Serialize, ToSchema)]
pub struct ImportSummary {
    created: usize,
    /// Tasks whose id you already have. They are left as they are, so an old
    /// export can't overwrite newer edits.
    skipped: usize,
    /// Custom fields added from the import's fields.yaml.
    fields_added: Vec<String>,
    problems: Vec<ImportProblem>,
}

/// The files that matter from an uploaded zip.
#[derive(Debug, Default)]
struct Unpacked {
    fields_yaml: Option<(usize, String)>,
    tasks: Vec<(String, Result<String, String>)>,
}

fn unpack(bytes: Vec<u8>) -> Result<Unpacked, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("not a zip file: {e}"))?;
    if archive.len() > MAX_ENTRIES {
        return Err(format!("the zip has more than {MAX_ENTRIES} files"));
    }
    let mut unpacked = Unpacked::default();
    let mut budget = MAX_UNPACKED_BYTES;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().map_err(|e| e.to_string())?.to_string();
        let parts: Vec<&str> = name.split('/').collect();
        // Skip macOS resource forks and hidden files, which are never tasks
        if parts.iter().any(|part| part.starts_with('.') || *part == "__MACOSX") {
            continue;
        }
        let file_name = *parts.last().unwrap_or(&"");

        // None marks the fields file; anything that is neither is skipped
        let stem = match file_name.strip_suffix(".md") {
            Some(stem) => Some(stem.to_string()),
            None if file_name == fields::FILE_NAME => None,
            None => continue,
        };

        // Read through a limit, so a small zip can't expand into gigabytes
        let mut buf = Vec::new();
        let read = (&mut entry).take(budget + 1).read_to_end(&mut buf).map_err(|e| format!("{name}: {e}"))?;
        if read as u64 > budget {
            return Err(format!("the zip unpacks to more than {} MB", MAX_UNPACKED_BYTES / 1024 / 1024));
        }
        budget -= read as u64;
        let text = String::from_utf8(buf).map_err(|_| "not UTF-8 text".to_string());

        match stem {
            Some(stem) => unpacked.tasks.push((stem, text)),
            None => {
                // When there are several, the one nearest the top of the zip wins
                let depth = parts.len();
                if unpacked.fields_yaml.as_ref().is_none_or(|(d, _)| depth < *d) {
                    unpacked.fields_yaml = Some((depth, text.map_err(|e| format!("{name}: {e}"))?));
                }
            }
        }
    }
    Ok(unpacked)
}

fn parse_time(value: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(value, &Rfc3339).ok()
}

/// Adds tasks from a zip of fields.yaml and markdown files, such as the old
/// app's data folder or an export. Fields from the zip that you don't have
/// yet are added; your existing ones are left alone.
#[utoipa::path(post, path = "/import", tag = "transfer", security(("session" = [])),
    request_body(content_type = "multipart/form-data", description = "A zip in the field named 'file'"),
    responses((status = 200, body = ImportSummary), (status = 400, body = ErrorBody), (status = 413)))]
pub async fn import(
    State(state): State<SharedState>,
    user: CurrentUser,
    mut multipart: Multipart,
) -> AppResult<Json<ImportSummary>> {
    let mut upload = None;
    while let Some(field) = multipart.next_field().await.map_err(|e| AppError::BadRequest(e.to_string()))? {
        if field.name() == Some("file") {
            upload = Some(field.bytes().await.map_err(|e| AppError::BadRequest(e.to_string()))?.to_vec());
        }
    }
    let upload = upload.ok_or_else(|| AppError::BadRequest("attach the zip as a field named 'file'".into()))?;
    let unpacked = tokio::task::spawn_blocking(move || unpack(upload))
        .await
        .map_err(anyhow::Error::from)?
        .map_err(AppError::BadRequest)?;

    let existing = field_defs::load(&state.pool, user.id).await?;
    let imported = match &unpacked.fields_yaml {
        Some((_, text)) => fields::parse(text).map_err(|e| AppError::BadRequest(e.0))?,
        None => Vec::new(),
    };
    let added: Vec<FieldDef> =
        imported.into_iter().filter(|def| !existing.iter().any(|have| have.key == def.key)).collect();
    let fields_added: Vec<String> = added.iter().map(|def| def.key.clone()).collect();
    let mut defs = existing;
    defs.extend(added);
    fields::validate(&defs).map_err(|e| AppError::BadRequest(e.0))?;

    let mut problems = Vec::new();
    let mut rows = Vec::new();
    for (stem, text) in unpacked.tasks {
        let file = format!("{stem}.md");
        let prepared = text.and_then(|text| {
            if stem.chars().count() > 200 || stem.chars().any(char::is_control) {
                return Err("the file name can't be used as a task id".to_string());
            }
            let parsed = taskfile::parse(&stem, &text, &defs).map_err(|e| e.to_string())?;
            let mut row =
                NewTaskRow::new(parsed.id, clean_title(&parsed.title).map_err(|e| e.to_string())?, parsed.status);
            row.body = clean_body(&parsed.body).map_err(|e| e.to_string())?;
            row.priority = parsed.priority;
            row.priority_set_at = parse_time(&parsed.priority_set);
            row.fields = compact_fields(&parsed.fields);
            check_links(&row.fields)?;
            row.extra = parsed.extra;
            row.created_at = parse_time(&parsed.created);
            row.updated_at = parse_time(&parsed.updated).or(row.created_at);
            row.sort_order = (parsed.order != 0).then_some(parsed.order);
            Ok(row)
        });
        match prepared {
            Ok(row) => rows.push(row),
            Err(error) => problems.push(ImportProblem { file, error }),
        }
    }

    let mut tx = state.pool.begin().await?;
    if !fields_added.is_empty() {
        sqlx::query("UPDATE users SET field_defs = $2, field_defs_version = field_defs_version + 1 WHERE id = $1")
            .bind(user.id)
            .bind(SqlJson(&defs))
            .execute(&mut *tx)
            .await?;
    }
    lock_user_lists(&mut tx, user.id).await?;
    let (mut created, mut skipped) = (0, 0);
    for row in rows {
        if insert_task(&mut tx, user.id, row).await? {
            created += 1;
        } else {
            skipped += 1;
        }
    }
    check_task_limit(&mut tx, user.id).await?;
    tx.commit().await?;
    metrics::counter!("stormcrow_tasks_created_total", "source" => "import").increment(created as u64);
    Ok(Json(ImportSummary { created, skipped, fields_added, problems }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, contents) in files {
            writer.start_file(*name, SimpleFileOptions::default()).unwrap();
            writer.write_all(contents).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn unpack_finds_tasks_and_the_top_fields_file() {
        let bytes = zip_of(&[
            ("gtd/tasks/a.md", b"---\ntitle: A\n---\n"),
            ("gtd/fields.yaml", b"fields: []\n"),
            ("gtd/tasks/old/fields.yaml", b"fields: nope\n"),
            ("gtd/tasks/.hidden.md", b"x"),
            ("__MACOSX/gtd/tasks/._a.md", b"x"),
            ("gtd/notes.txt", b"x"),
            ("gtd/tasks/bad.md", &[0xff, 0xfe]),
        ]);
        let unpacked = unpack(bytes).unwrap();
        assert_eq!(unpacked.fields_yaml.unwrap().1, "fields: []\n");
        let names: Vec<&str> = unpacked.tasks.iter().map(|(stem, _)| stem.as_str()).collect();
        assert_eq!(names, ["a", "bad"]);
        assert!(unpacked.tasks[1].1.is_err(), "a file that isn't UTF-8 is reported, not imported");
    }

    #[test]
    fn unpack_refuses_zip_bombs_and_junk() {
        assert!(unpack(b"not a zip".to_vec()).is_err());
        let big = vec![b'a'; (MAX_UNPACKED_BYTES + 1) as usize];
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file(
                "tasks/big.md",
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
            )
            .unwrap();
        writer.write_all(&big).unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        assert!(bytes.len() < 1024 * 1024, "the test zip itself is small");
        assert!(unpack(bytes).unwrap_err().contains("unpacks to more than"));
    }
}
