//! The markdown task file format: YAML front matter plus a markdown body.
//! It is used only for import and export; tasks live in the database.

use std::collections::{HashMap, HashSet};

use saphyr::{LoadableYamlNode, Mapping, Scalar, Yaml, YamlOwned};
use serde_json::{Map, Value};

use crate::fields::is_reserved;
use crate::frontmatter;
use crate::model::{FieldDef, FieldMap, FieldValue, Priority, Status};
use crate::yaml::{as_i64, as_string, cow_str, emit, from_json, key_string, to_json};

/// One task as it appears in a file. The id is the filename stem, so it stays
/// unique even when a sync tool drops a conflicted copy next to the original;
/// "conflict" is set when the id in the front matter disagrees with it.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskFile {
    pub id: String,
    pub conflict: bool,
    pub title: String,
    pub status: Status,
    pub priority: Priority,
    pub priority_set: String,
    pub order: i64,
    pub created: String,
    pub updated: String,
    pub fields: FieldMap,
    pub extra: Map<String, Value>,
    pub body: String,
}

impl TaskFile {
    pub fn new(id: &str, title: &str) -> Self {
        TaskFile {
            id: id.into(),
            conflict: false,
            title: title.into(),
            status: Status::Inbox,
            priority: Priority::default(),
            priority_set: String::new(),
            order: 0,
            created: String::new(),
            updated: String::new(),
            fields: FieldMap::new(),
            extra: Map::new(),
            body: String::new(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error(transparent)]
    Unterminated(#[from] frontmatter::Unterminated),
    #[error("front matter: {0}")]
    Yaml(String),
    #[error("front matter is not a mapping")]
    NotMapping,
}

/// Turns file contents into a task. Front-matter keys that aren't reserved or
/// defined fields are kept in "extra" so that anything another editor added
/// survives a round trip.
pub fn parse(id: &str, input: &str, defs: &[FieldDef]) -> Result<TaskFile, ParseError> {
    let (front_matter, body) = frontmatter::split(input)?;
    let mut raw: Vec<(String, YamlOwned)> = Vec::new();
    if let Some(front_matter) = front_matter.filter(|fm| !fm.trim().is_empty()) {
        let docs = YamlOwned::load_from_str(&front_matter).map_err(|e| ParseError::Yaml(e.to_string()))?;
        match docs.into_iter().next() {
            None | Some(YamlOwned::Value(saphyr::ScalarOwned::Null)) => {}
            Some(YamlOwned::Mapping(map)) => raw = map.into_iter().map(|(k, v)| (key_string(&k), v)).collect(),
            Some(_) => return Err(ParseError::NotMapping),
        }
    }
    let get = |key: &str| raw.iter().find(|(k, _)| k == key).map(|(_, v)| v);
    let get_string = |key: &str| get(key).map(as_string).unwrap_or_default();

    let mut task = TaskFile::new(id, id);
    let front_matter_id = get_string("id");
    task.conflict = !front_matter_id.is_empty() && front_matter_id != id;
    let title = get_string("title");
    if !title.is_empty() {
        task.title = title;
    }
    task.status = Status::parse(&get_string("status")).unwrap_or(Status::Inbox);
    task.priority = Priority::parse(&get_string("priority")).unwrap_or_default();
    task.priority_set = get_string("priority_set");
    task.order = get("order").map(as_i64).unwrap_or(0);
    task.created = get_string("created");
    task.updated = get_string("updated");

    let defined: HashSet<&str> = defs.iter().map(|def| def.key.as_str()).collect();
    for (key, value) in &raw {
        if is_reserved(key) {
            continue;
        }
        if defined.contains(key.as_str())
            && let Some(values) = parse_field_values(value)
        {
            if !values.is_empty() {
                task.fields.insert(key.clone(), values);
            }
            continue;
        }
        task.extra.insert(key.clone(), to_json(value));
    }
    task.body = normalize_body(&body);
    Ok(task)
}

/// Reads a field's value leniently by shape: a scalar or list of scalars is
/// text, a {url, label} mapping or list of them is links. None means the
/// shape is something else, so the caller can keep it in "extra" instead of
/// dropping it.
fn parse_field_values(value: &YamlOwned) -> Option<Vec<FieldValue>> {
    let items = match value {
        YamlOwned::Sequence(items) => items.iter().collect::<Vec<_>>(),
        other => vec![other],
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let value = parse_field_value(item)?;
        if !value.is_empty() {
            out.push(value);
        }
    }
    Some(out)
}

fn parse_field_value(value: &YamlOwned) -> Option<FieldValue> {
    match value {
        YamlOwned::Value(saphyr::ScalarOwned::Null) => Some(FieldValue::default()),
        YamlOwned::Mapping(_) => {
            if let Some(url) = crate::yaml::mapping_get(value, "url") {
                let label = crate::yaml::mapping_get(value, "label").map(as_string).unwrap_or_default();
                return Some(FieldValue::link(as_string(url), label));
            }
            crate::yaml::mapping_get(value, "text").map(|text| FieldValue::text(as_string(text)))
        }
        YamlOwned::Sequence(_) => None,
        other => Some(FieldValue::text(as_string(other))),
    }
}

/// Renders a task with deterministic front matter: reserved keys first, then
/// fields in definition order, then extra keys sorted.
pub fn format(task: &TaskFile, defs: &[FieldDef]) -> String {
    let mut root = Mapping::new();
    root.insert(cow_str("id"), cow_str(&task.id));
    root.insert(cow_str("title"), cow_str(&task.title));
    root.insert(cow_str("status"), cow_str(task.status.as_str()));
    root.insert(cow_str("priority"), cow_str(task.priority.as_str()));
    root.insert(cow_str("order"), Yaml::Value(Scalar::Integer(task.order)));
    root.insert(cow_str("created"), cow_str(&task.created));
    root.insert(cow_str("updated"), cow_str(&task.updated));
    if !task.priority_set.is_empty() {
        root.insert(cow_str("priority_set"), cow_str(&task.priority_set));
    }

    let def_by_key: HashMap<&str, &FieldDef> = defs.iter().map(|def| (def.key.as_str(), def)).collect();
    let mut keys: Vec<&str> = defs.iter().map(|def| def.key.as_str()).collect();
    let mut leftovers: Vec<&str> =
        task.fields.keys().map(String::as_str).filter(|key| !def_by_key.contains_key(key)).collect();
    leftovers.sort_unstable();
    keys.extend(leftovers);

    let mut written = HashSet::new();
    for key in keys {
        let values = compact_values(task.fields.get(key).map(Vec::as_slice).unwrap_or_default());
        if values.is_empty() || is_reserved(key) {
            continue;
        }
        let node = match def_by_key.get(key) {
            Some(def) if !def.repeatable && values.len() == 1 => field_node(&values[0]),
            _ => Yaml::Sequence(values.iter().map(field_node).collect()),
        };
        root.insert(cow_str(key), node);
        written.insert(key);
    }

    let mut extra_keys: Vec<&String> =
        task.extra.keys().filter(|key| !is_reserved(key) && !written.contains(key.as_str())).collect();
    extra_keys.sort_unstable();
    for key in extra_keys {
        root.insert(cow_str(key), from_json(&task.extra[key]));
    }

    let mut body = task.body.clone();
    if !body.is_empty() {
        body.push('\n');
    }
    frontmatter::join(&emit(root), &body)
}

/// Picks the YAML shape from the value itself: links become {url, label}
/// mappings, anything else a plain scalar.
fn field_node(value: &FieldValue) -> Yaml<'static> {
    if value.url.is_empty() {
        return cow_str(&value.text);
    }
    let mut map = Mapping::new();
    map.insert(cow_str("url"), cow_str(&value.url));
    if !value.label.is_empty() {
        map.insert(cow_str("label"), cow_str(&value.label));
    }
    Yaml::Mapping(map)
}

/// Trims every value and drops the ones with neither a URL nor text.
pub fn compact_values(values: &[FieldValue]) -> Vec<FieldValue> {
    values
        .iter()
        .map(|value| FieldValue {
            text: value.text.trim().to_string(),
            url: value.url.trim().to_string(),
            label: value.label.trim().to_string(),
        })
        .filter(|value| !value.url.is_empty() || !value.text.is_empty())
        .collect()
}

/// Applies compact_values to every field and drops fields left empty.
pub fn compact_fields(fields: &FieldMap) -> FieldMap {
    fields
        .iter()
        .filter_map(|(key, values)| {
            let values = compact_values(values);
            (!values.is_empty()).then(|| (key.clone(), values))
        })
        .collect()
}

/// Refuses link values that aren't web or email addresses, so that a link
/// from an imported file can never be a "javascript:" URL.
pub fn check_links(fields: &FieldMap) -> Result<(), String> {
    for (key, values) in fields {
        for value in values.iter().filter(|value| !value.url.is_empty()) {
            let url = value.url.to_ascii_lowercase();
            if !["http://", "https://", "mailto:"].iter().any(|scheme| url.starts_with(scheme)) {
                return Err(format!("{key}: {:?} is not an http, https or mailto link", value.url));
            }
        }
    }
    Ok(())
}

pub fn normalize_body(body: &str) -> String {
    body.replace("\r\n", "\n").trim_matches('\n').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields;
    use serde_json::json;

    fn test_defs() -> Vec<FieldDef> {
        let mut defs = fields::defaults();
        defs.push(FieldDef { label: "Notes".into(), ..FieldDef::text("notes") });
        defs.push(FieldDef { label: "Aliases".into(), repeatable: true, ..FieldDef::text("aliases") });
        defs.push(FieldDef { label: "PR".into(), ..FieldDef::link("pr") });
        defs
    }

    const ID: &str = "01J9Q0E3K5VZ2W4M8N6P7R9S1T";

    const SAMPLE: &str = r#"---
id: 01J9Q0E3K5VZ2W4M8N6P7R9S1T
title: 'Fix: cataloguing search'
status: focus
order: 3000
created: 2026-09-10T14:03:11Z
updated: "2026-09-10T15:20:00Z"
zoho:
  - url: https://desk.zoho.com/agent/o/d/tickets/details/123
    label: "218444: Cataloguing search returns no results"
claude_session:
  - url: https://claude.ai/code/session_abc
    label: session_abc
notes: single text value
aliases: [one, two]
pr:
  url: https://github.com/x/y/pull/1
  label: PR 1
tags: [koha]
nested:
  a: 1
  b: [x, y]
---
Steps so far:

- reproduced on **staging**
- see [ticket](https://desk.zoho.com/...)
"#;

    #[test]
    fn parse_sample() {
        let task = parse(ID, SAMPLE, &test_defs()).unwrap();
        assert!(!task.conflict, "a matching id should not be a conflict");
        assert_eq!(task.title, "Fix: cataloguing search");
        assert_eq!(task.status, Status::Focus);
        assert_eq!(task.order, 3000);
        assert_eq!(task.priority, Priority::Whenever, "a file without a priority is 'whenever'");
        assert_eq!(task.created, "2026-09-10T14:03:11Z");
        assert_eq!(task.updated, "2026-09-10T15:20:00Z");
        let want: FieldMap = [
            (
                "zoho",
                vec![FieldValue::link(
                    "https://desk.zoho.com/agent/o/d/tickets/details/123",
                    "218444: Cataloguing search returns no results",
                )],
            ),
            ("claude_session", vec![FieldValue::link("https://claude.ai/code/session_abc", "session_abc")]),
            ("notes", vec![FieldValue::text("single text value")]),
            ("aliases", vec![FieldValue::text("one"), FieldValue::text("two")]),
            ("pr", vec![FieldValue::link("https://github.com/x/y/pull/1", "PR 1")]),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        assert_eq!(task.fields, want);
        assert_eq!(Value::Object(task.extra.clone()), json!({"tags": ["koha"], "nested": {"a": 1, "b": ["x", "y"]}}));
        assert!(task.body.starts_with("Steps so far:\n\n- reproduced"), "body = {:?}", task.body);
        assert!(!task.body.ends_with('\n'));
    }

    #[test]
    fn format_round_trip() {
        let defs = test_defs();
        let first = parse(ID, SAMPLE, &defs).unwrap();
        let out1 = format(&first, &defs);
        let second = parse(ID, &out1, &defs).unwrap_or_else(|e| panic!("re-parse: {e}\n{out1}"));
        assert_eq!(first, second, "parse(format(x)) != x\n{out1}");
        let out2 = format(&second, &defs);
        assert_eq!(out1, out2, "format is not stable");
        for needle in ["tags:", "nested:", "- koha", "notes: single text value", "aliases:", "pr:\n  url:"] {
            assert!(out1.contains(needle), "formatted output lacks {needle:?}:\n{out1}");
        }
        assert!(out1.starts_with(&format!("---\nid: {ID}\ntitle:")), "reserved keys should come first:\n{out1}");
    }

    #[test]
    fn priority_round_trip() {
        let defs = test_defs();
        let mut task = TaskFile::new("x", "T");
        task.priority = Priority::ThisWeek;
        task.priority_set = "2026-11-18T12:00:00Z".into();
        let out = format(&task, &defs);
        assert!(out.contains("priority: this_week\n"), "{out}");
        let back = parse("x", &out, &defs).unwrap();
        assert_eq!(back.priority, Priority::ThisWeek);
        assert_eq!(back.priority_set, "2026-11-18T12:00:00Z");
        assert!(back.extra.is_empty(), "priority keys must not land in extra: {:?}", back.extra);
    }

    #[test]
    fn parse_edge_cases() {
        let defs = test_defs();

        let task = parse("note", "Just a note dropped into the folder\n", &defs).unwrap();
        assert_eq!(task.title, "note");
        assert_eq!(task.status, Status::Inbox);
        assert_eq!(task.body, "Just a note dropped into the folder");
        assert!(!task.conflict);

        let task = parse("copy", "---\nid: original\ntitle: T\nstatus: focus\n---\n", &defs).unwrap();
        assert!(task.conflict);
        assert_eq!(task.id, "copy");
        assert_eq!(task.status, Status::Focus);
        let again = parse("copy", &format(&task, &defs), &defs).unwrap();
        assert!(!again.conflict, "formatting should write the filename id and clear the conflict");

        let task =
            parse("x", "---\ntitle: bad status\nstatus: someday\norder: '42'\n---\r\n\r\nbody line\r\n\r\n\r\n", &defs)
                .unwrap();
        assert_eq!(task.status, Status::Inbox);
        assert_eq!(task.order, 42);
        assert_eq!(task.body, "body line");

        let task = parse("x", "---\ntitle: x\nzoho: {foo: bar}\nnotes: [a, {text: b}]\n---\n", &defs).unwrap();
        assert!(task.extra.contains_key("zoho"), "an unrecognized shape for a defined field should be kept in extra");
        assert_eq!(task.fields["notes"], vec![FieldValue::text("a"), FieldValue::text("b")]);
        assert!(format(&task, &defs).contains("zoho:"), "the kept shape should be written back");

        assert!(parse("x", "---\ntitle: never closed\n", &defs).is_err());
        assert!(matches!(parse("x", "---\n- not a mapping\n---\n", &defs), Err(ParseError::NotMapping)));
    }

    #[test]
    fn format_shapes() {
        let defs = test_defs();
        let mut task = TaskFile::new("x", "T");
        let fields: [(&str, Vec<FieldValue>); 6] = [
            ("notes", vec![FieldValue::text("  padded  ")]),
            ("aliases", vec![FieldValue::text("a")]),
            ("pr", vec![FieldValue::link("https://x/pull/1", ""), FieldValue::link("https://x/pull/2", "")]),
            ("slack", vec![FieldValue::text("typed text in a link field")]),
            ("zoho", vec![FieldValue::link("  ", ""), FieldValue { label: "label only".into(), ..Default::default() }]),
            ("gone", vec![FieldValue::text("field whose definition was removed")]),
        ];
        task.fields = fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        task.extra = json!({"id": "ignored", "custom": true}).as_object().unwrap().clone();
        let out = format(&task, &defs);
        for needle in [
            "notes: padded\n",
            "aliases:\n  - a\n",
            // saphyr quotes any string containing ':', where the Go encoder did not; both read back the same
            "pr:\n  - url: \"https://x/pull/1\"\n  - url: \"https://x/pull/2\"\n",
            "slack:\n  - typed text in a link field\n",
            "gone:\n  - field whose definition was removed\n",
            "custom: true\n",
        ] {
            assert!(out.contains(needle), "missing {needle:?} in:\n{out}");
        }
        assert!(!out.contains("zoho:"), "empty values should be dropped:\n{out}");
        assert_eq!(out.matches("id:").count(), 1, "a reserved key in extra must not be written twice:\n{out}");
        let back = parse("x", &out, &defs).unwrap();
        assert_eq!(back.fields["notes"][0].text, "padded");
        assert_eq!(back.fields["pr"].len(), 2);
        assert_eq!(back.extra["custom"], json!(true));
        assert!(back.extra.contains_key("gone"), "an undefined field should come back through extra");
    }

    #[test]
    fn unknown_keys_survive_with_their_values() {
        let defs = test_defs();
        let input = "---\ntitle: T\nzeta: last\nalpha: [1, 2.5, true, null]\nmiddle: {deep: {deeper: yes}}\n---\n";
        let task = parse("x", input, &defs).unwrap();
        let back = parse("x", &format(&task, &defs), &defs).unwrap();
        assert_eq!(back.extra, task.extra);
        assert_eq!(back.extra["alpha"], json!([1, 2.5, true, null]));
        assert_eq!(back.extra["middle"], json!({"deep": {"deeper": "yes"}}), "YAML 1.2 reads 'yes' as a string");
    }
}
