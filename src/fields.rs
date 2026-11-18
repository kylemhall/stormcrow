//! Custom field definitions: defaults, validation, and the fields.yaml
//! interchange format.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use saphyr::{LoadableYamlNode, Mapping, Scalar, Yaml, YamlOwned};

use crate::model::{FieldDef, FieldType, RESOLVER_REGEX, RESOLVER_SLACK, RESOLVER_ZOHO_DESK, ResolverSpec};
use crate::yaml::{as_string, cow_str, emit, mapping_get};

/// The definitions file inside an import or export.
pub const FILE_NAME: &str = "fields.yaml";

static KEY_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9_]*$").unwrap());

/// Front-matter keys the task itself uses, so no custom field can.
pub const RESERVED: [&str; 8] = ["id", "title", "status", "priority", "priority_set", "order", "created", "updated"];

pub fn is_reserved(key: &str) -> bool {
    RESERVED.contains(&key)
}

/// The fields a new user starts with.
pub fn defaults() -> Vec<FieldDef> {
    vec![
        FieldDef {
            key: "zoho".into(),
            label: "Zoho ticket".into(),
            kind: FieldType::Link,
            repeatable: true,
            resolver: Some(ResolverSpec { kind: RESOLVER_ZOHO_DESK.into(), ..Default::default() }),
        },
        FieldDef {
            key: "slack".into(),
            label: "Slack".into(),
            kind: FieldType::Link,
            repeatable: true,
            resolver: Some(ResolverSpec { kind: RESOLVER_SLACK.into(), ..Default::default() }),
        },
        FieldDef {
            key: "claude_session".into(),
            label: "Claude session".into(),
            kind: FieldType::Link,
            repeatable: true,
            resolver: Some(ResolverSpec {
                kind: RESOLVER_REGEX.into(),
                pattern: "session_[A-Za-z0-9]+".into(),
                label: "${0}".into(),
            }),
        },
    ]
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Invalid(pub String);

/// Checks keys, types and resolver specs.
pub fn validate(defs: &[FieldDef]) -> Result<(), Invalid> {
    let mut seen = HashSet::new();
    for (index, def) in defs.iter().enumerate() {
        if !KEY_RE.is_match(&def.key) {
            return Err(Invalid(format!("field {}: key {:?} must match {}", index + 1, def.key, KEY_RE.as_str())));
        }
        if is_reserved(&def.key) {
            return Err(Invalid(format!("field {:?}: key is reserved", def.key)));
        }
        if !seen.insert(def.key.as_str()) {
            return Err(Invalid(format!("field {:?}: duplicate key", def.key)));
        }
        let Some(resolver) = def.resolver.as_ref().filter(|resolver| !resolver.kind.is_empty()) else {
            continue;
        };
        if def.kind != FieldType::Link {
            return Err(Invalid(format!("field {:?}: only link fields can have a resolver", def.key)));
        }
        match resolver.kind.as_str() {
            RESOLVER_REGEX => {
                if resolver.pattern.is_empty() {
                    return Err(Invalid(format!("field {:?}: regex resolver needs a pattern", def.key)));
                }
                if let Err(e) = Regex::new(&resolver.pattern) {
                    return Err(Invalid(format!("field {:?}: error parsing regexp: {e}", def.key)));
                }
            }
            RESOLVER_SLACK | RESOLVER_ZOHO_DESK => {}
            other => return Err(Invalid(format!("field {:?}: unknown resolver {other:?}", def.key))),
        }
    }
    Ok(())
}

/// Fills in defaults: an empty label becomes the key, and a resolver with no
/// type is dropped.
pub fn normalize(defs: Vec<FieldDef>) -> Vec<FieldDef> {
    defs.into_iter()
        .map(|mut def| {
            if def.label.trim().is_empty() {
                def.label = def.key.clone();
            }
            if def.resolver.as_ref().is_some_and(|resolver| resolver.kind.is_empty()) {
                def.resolver = None;
            }
            def
        })
        .collect()
}

/// Reads and validates a fields.yaml document.
pub fn parse(input: &str) -> Result<Vec<FieldDef>, Invalid> {
    let docs = YamlOwned::load_from_str(input).map_err(|e| Invalid(format!("{FILE_NAME}: {e}")))?;
    let Some(root) = docs.into_iter().next() else {
        return Ok(Vec::new());
    };
    let items = match mapping_get(&root, "fields") {
        None | Some(YamlOwned::Value(saphyr::ScalarOwned::Null)) => return Ok(Vec::new()),
        Some(YamlOwned::Sequence(items)) => items,
        Some(_) => return Err(Invalid(format!("{FILE_NAME}: 'fields' must be a list"))),
    };
    let mut defs = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        if !matches!(item, YamlOwned::Mapping(_)) {
            return Err(Invalid(format!("{FILE_NAME}: field {} is not a mapping", index + 1)));
        }
        let text = |key: &str| mapping_get(item, key).map(as_string).unwrap_or_default();
        let kind = match text("type").as_str() {
            "text" => FieldType::Text,
            "link" => FieldType::Link,
            other => {
                return Err(Invalid(format!(
                    "field {:?}: type must be \"text\" or \"link\", not {other:?}",
                    text("key")
                )));
            }
        };
        let resolver = match mapping_get(item, "resolver") {
            Some(spec @ YamlOwned::Mapping(_)) => {
                let field = |key: &str| mapping_get(spec, key).map(as_string).unwrap_or_default();
                Some(ResolverSpec { kind: field("type"), pattern: field("pattern"), label: field("label") })
            }
            _ => None,
        };
        defs.push(FieldDef {
            key: text("key"),
            label: text("label"),
            kind,
            repeatable: matches!(
                mapping_get(item, "repeatable"),
                Some(YamlOwned::Value(saphyr::ScalarOwned::Boolean(true)))
            ),
            resolver,
        });
    }
    validate(&defs)?;
    Ok(normalize(defs))
}

/// Writes definitions as a fields.yaml document.
pub fn format(defs: &[FieldDef]) -> String {
    let mut items = Vec::with_capacity(defs.len());
    for def in defs {
        let mut item = Mapping::new();
        item.insert(cow_str("key"), cow_str(&def.key));
        item.insert(cow_str("label"), cow_str(&def.label));
        item.insert(
            cow_str("type"),
            cow_str(match def.kind {
                FieldType::Text => "text",
                FieldType::Link => "link",
            }),
        );
        item.insert(cow_str("repeatable"), Yaml::Value(Scalar::Boolean(def.repeatable)));
        if let Some(resolver) = &def.resolver {
            let mut spec = Mapping::new();
            spec.insert(cow_str("type"), cow_str(&resolver.kind));
            if !resolver.pattern.is_empty() {
                spec.insert(cow_str("pattern"), cow_str(&resolver.pattern));
            }
            if !resolver.label.is_empty() {
                spec.insert(cow_str("label"), cow_str(&resolver.label));
            }
            item.insert(cow_str("resolver"), Yaml::Mapping(spec));
        }
        items.push(Yaml::Mapping(item));
    }
    let mut root = Mapping::new();
    root.insert(cow_str("fields"), Yaml::Sequence(items));
    emit(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(key: &str, resolver: Option<ResolverSpec>) -> FieldDef {
        FieldDef { resolver, ..FieldDef::link(key) }
    }

    fn spec(kind: &str, pattern: &str) -> Option<ResolverSpec> {
        Some(ResolverSpec { kind: kind.into(), pattern: pattern.into(), label: String::new() })
    }

    #[test]
    fn defaults_are_valid() {
        let defs = defaults();
        assert_eq!(defs.len(), 3);
        assert_eq!(defs[0].key, "zoho");
        assert_eq!(defs[2].resolver.as_ref().unwrap().kind, RESOLVER_REGEX);
        validate(&defs).unwrap();
    }

    #[test]
    fn validate_cases() {
        let cases: Vec<(&str, Vec<FieldDef>, &str)> = vec![
            ("ok", defaults(), ""),
            ("empty", vec![], ""),
            ("bad key", vec![FieldDef::text("Zoho Ticket")], "must match"),
            ("reserved", vec![FieldDef::text("title")], "reserved"),
            ("reserved priority", vec![FieldDef::text("priority")], "reserved"),
            ("duplicate", vec![FieldDef::text("a"), FieldDef::link("a")], "duplicate"),
            (
                "resolver on text",
                vec![FieldDef { resolver: spec("slack", ""), ..FieldDef::text("a") }],
                "only link fields",
            ),
            ("regex no pattern", vec![link("a", spec("regex", ""))], "needs a pattern"),
            ("regex bad pattern", vec![link("a", spec("regex", "("))], "error parsing regexp"),
            ("unknown resolver", vec![link("a", spec("jira", ""))], "unknown resolver"),
            ("empty resolver type is none", vec![link("a", Some(ResolverSpec::default()))], ""),
        ];
        for (name, defs, want) in cases {
            match (validate(&defs), want) {
                (Ok(()), "") => {}
                (Ok(()), want) => panic!("{name}: expected an error containing {want:?}"),
                (Err(e), "") => panic!("{name}: unexpected error {e}"),
                (Err(e), want) => assert!(e.0.contains(want), "{name}: {e} should contain {want:?}"),
            }
        }
    }

    #[test]
    fn format_parse_round_trip() {
        let input = vec![
            FieldDef { label: String::new(), ..FieldDef::text("notes") },
            FieldDef {
                key: "pr".into(),
                label: "Pull request".into(),
                kind: FieldType::Link,
                repeatable: true,
                resolver: Some(ResolverSpec {
                    kind: RESOLVER_REGEX.into(),
                    pattern: r"pull/(\d+)".into(),
                    label: "PR #${1}".into(),
                }),
            },
            FieldDef { label: "Plain link".into(), resolver: Some(ResolverSpec::default()), ..FieldDef::link("plain") },
        ];
        let out = parse(&format(&input)).unwrap();
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].label, "notes", "an empty label should default to the key");
        assert_eq!(out[1].resolver.as_ref().unwrap().label, "PR #${1}");
        assert!(out[1].repeatable);
        assert_eq!(out[2].resolver, None, "an empty resolver should be dropped");
        assert_eq!(parse(&format(&out)).unwrap(), out);
    }

    #[test]
    fn parse_reads_the_old_apps_file() {
        let input = "fields:\n  - key: zoho\n    label: Zoho ticket\n    type: link\n    repeatable: true\n    resolver: { type: zoho_desk }\n  - key: claude_session\n    label: Claude session\n    type: link\n    repeatable: true\n    resolver: { type: regex, pattern: 'session_[A-Za-z0-9]+', label: '${0}' }\n";
        let defs = parse(input).unwrap();
        assert_eq!(defs.len(), 2);
        assert_eq!(defs[1].resolver.as_ref().unwrap().pattern, "session_[A-Za-z0-9]+");
    }

    #[test]
    fn parse_rejects_bad_files() {
        assert!(parse("fields:\n  - key: id\n    type: text\n").unwrap_err().0.contains("reserved"));
        assert!(parse("fields:\n  - key: a\n    type: date\n").unwrap_err().0.contains("type must be"));
        assert!(parse("fields: nope\n").unwrap_err().0.contains("must be a list"));
        assert!(parse("").unwrap().is_empty());
    }
}
