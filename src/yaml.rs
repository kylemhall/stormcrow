//! Small helpers over saphyr: lenient scalar reads, conversion to and from
//! JSON, and emitting a document without the leading "---".

use std::borrow::Cow;

use saphyr::{Mapping, Scalar, ScalarOwned, Yaml, YamlEmitter, YamlOwned};
use serde_json::{Map, Number, Value};

pub fn cow_str(s: &str) -> Yaml<'static> {
    Yaml::Value(Scalar::String(Cow::Owned(s.to_string())))
}

/// Looks a string key up in a mapping node.
pub fn mapping_get<'a>(node: &'a YamlOwned, key: &str) -> Option<&'a YamlOwned> {
    let YamlOwned::Mapping(map) = node else {
        return None;
    };
    map.iter().find(|(k, _)| key_string(k) == key).map(|(_, v)| v)
}

/// Mapping keys are usually strings, but YAML allows any scalar.
pub fn key_string(key: &YamlOwned) -> String {
    as_string(key)
}

/// Reads any node as a string the way a person would expect to see it.
pub fn as_string(node: &YamlOwned) -> String {
    match node {
        YamlOwned::Value(ScalarOwned::String(s)) => s.clone(),
        YamlOwned::Value(ScalarOwned::Integer(i)) => i.to_string(),
        YamlOwned::Value(ScalarOwned::FloatingPoint(f)) => f.into_inner().to_string(),
        YamlOwned::Value(ScalarOwned::Boolean(b)) => b.to_string(),
        YamlOwned::Value(ScalarOwned::Null) | YamlOwned::BadValue | YamlOwned::Alias(_) => String::new(),
        YamlOwned::Representation(s, _, _) => s.clone(),
        YamlOwned::Tagged(_, inner) => as_string(inner),
        YamlOwned::Sequence(_) | YamlOwned::Mapping(_) => to_json(node).to_string(),
    }
}

/// Reads a node as an integer, accepting numeric strings and truncating floats.
pub fn as_i64(node: &YamlOwned) -> i64 {
    match node {
        YamlOwned::Value(ScalarOwned::Integer(i)) => *i,
        YamlOwned::Value(ScalarOwned::FloatingPoint(f)) => f.into_inner() as i64,
        YamlOwned::Value(ScalarOwned::String(s)) => s.trim().parse().unwrap_or(0),
        YamlOwned::Tagged(_, inner) => as_i64(inner),
        _ => 0,
    }
}

/// Converts a YAML node to JSON. Tags are dropped, non-string keys are
/// written as strings, and values JSON can't hold become null.
pub fn to_json(node: &YamlOwned) -> Value {
    match node {
        YamlOwned::Value(ScalarOwned::Null) | YamlOwned::BadValue | YamlOwned::Alias(_) => Value::Null,
        YamlOwned::Value(ScalarOwned::Boolean(b)) => Value::Bool(*b),
        YamlOwned::Value(ScalarOwned::Integer(i)) => Value::Number((*i).into()),
        YamlOwned::Value(ScalarOwned::FloatingPoint(f)) => {
            Number::from_f64(f.into_inner()).map(Value::Number).unwrap_or(Value::Null)
        }
        YamlOwned::Value(ScalarOwned::String(s)) => Value::String(s.clone()),
        YamlOwned::Representation(s, _, _) => Value::String(s.clone()),
        YamlOwned::Tagged(_, inner) => to_json(inner),
        YamlOwned::Sequence(items) => Value::Array(items.iter().map(to_json).collect()),
        YamlOwned::Mapping(map) => {
            Value::Object(map.iter().map(|(k, v)| (key_string(k), to_json(v))).collect::<Map<_, _>>())
        }
    }
}

/// Converts JSON to a YAML node for emitting.
pub fn from_json(value: &Value) -> Yaml<'static> {
    match value {
        Value::Null => Yaml::Value(Scalar::Null),
        Value::Bool(b) => Yaml::Value(Scalar::Boolean(*b)),
        Value::Number(n) => match n.as_i64() {
            Some(i) => Yaml::Value(Scalar::Integer(i)),
            None => Yaml::Value(Scalar::FloatingPoint(n.as_f64().unwrap_or_default().into())),
        },
        Value::String(s) => cow_str(s),
        Value::Array(items) => Yaml::Sequence(items.iter().map(from_json).collect()),
        Value::Object(map) => {
            let mut out = Mapping::new();
            for (k, v) in map {
                out.insert(cow_str(k), from_json(v));
            }
            Yaml::Mapping(out)
        }
    }
}

/// Emits a mapping as block YAML with a trailing newline and no "---".
pub fn emit(root: Mapping<'static>) -> String {
    if root.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    YamlEmitter::new(&mut out).dump(&Yaml::Mapping(root)).expect("writing YAML to a String cannot fail");
    let mut out = out.strip_prefix("---\n").unwrap_or(&out).to_string();
    out.push('\n');
    out
}
