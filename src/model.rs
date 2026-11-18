use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// The lists a task can be on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[sqlx(type_name = "task_status", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Inbox,
    Backlog,
    Focus,
    Done,
}

impl Status {
    pub const ALL: [Status; 4] = [Status::Inbox, Status::Backlog, Status::Focus, Status::Done];

    pub fn as_str(self) -> &'static str {
        match self {
            Status::Inbox => "inbox",
            Status::Backlog => "backlog",
            Status::Focus => "focus",
            Status::Done => "done",
        }
    }

    pub fn parse(s: &str) -> Option<Status> {
        Status::ALL.into_iter().find(|status| status.as_str() == s)
    }
}

/// How urgent a task is, from low to high. The key is stored, the label is
/// only for display, so labels can change without a data migration.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, sqlx::Type, ToSchema,
)]
#[sqlx(type_name = "task_priority", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    #[default]
    Whenever,
    Soon,
    ThisWeek,
    Today,
    Now,
}

impl Priority {
    pub const ALL: [Priority; 5] =
        [Priority::Whenever, Priority::Soon, Priority::ThisWeek, Priority::Today, Priority::Now];

    pub fn as_str(self) -> &'static str {
        match self {
            Priority::Whenever => "whenever",
            Priority::Soon => "soon",
            Priority::ThisWeek => "this_week",
            Priority::Today => "today",
            Priority::Now => "now",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Priority::Whenever => "No rush",
            Priority::Soon => "Soon",
            Priority::ThisWeek => "This week",
            Priority::Today => "Today",
            Priority::Now => "Now",
        }
    }

    pub fn parse(s: &str) -> Option<Priority> {
        Priority::ALL.into_iter().find(|priority| priority.as_str() == s)
    }

    /// Reads a priority the way a person might say or type it: the key, the
    /// label, or a few spoken variants, ignoring case and punctuation.
    pub fn parse_loose(s: &str) -> Option<Priority> {
        let normalized: String =
            s.trim().to_lowercase().chars().filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '_').collect();
        let normalized = normalized.replace('_', " ");
        match normalized.trim() {
            "whenever" | "no rush" | "low" | "someday" => Some(Priority::Whenever),
            "soon" | "sometime soon" => Some(Priority::Soon),
            "this week" | "week" => Some(Priority::ThisWeek),
            "today" => Some(Priority::Today),
            "now" | "asap" | "urgent" | "right now" => Some(Priority::Now),
            _ => None,
        }
    }
}

/// One value of a custom field. Text fields fill "text"; link fields fill
/// "url" and "label".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FieldValue {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

impl FieldValue {
    pub fn text(text: impl Into<String>) -> Self {
        FieldValue { text: text.into(), ..Default::default() }
    }

    pub fn link(url: impl Into<String>, label: impl Into<String>) -> Self {
        FieldValue { url: url.into(), label: label.into(), ..Default::default() }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.url.is_empty() && self.label.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum FieldType {
    Text,
    Link,
}

/// How a pasted URL gets its label.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ResolverSpec {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pattern: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

pub const RESOLVER_REGEX: &str = "regex";
pub const RESOLVER_SLACK: &str = "slack";
pub const RESOLVER_ZOHO_DESK: &str = "zoho_desk";

/// One user-defined custom field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FieldDef {
    pub key: String,
    #[serde(default)]
    pub label: String,
    #[serde(rename = "type")]
    pub kind: FieldType,
    #[serde(default)]
    pub repeatable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolver: Option<ResolverSpec>,
}

impl FieldDef {
    pub fn text(key: &str) -> Self {
        FieldDef { key: key.into(), label: key.into(), kind: FieldType::Text, repeatable: false, resolver: None }
    }

    pub fn link(key: &str) -> Self {
        FieldDef { key: key.into(), label: key.into(), kind: FieldType::Link, repeatable: false, resolver: None }
    }
}

/// Custom field values keyed by field key, in a stable order.
pub type FieldMap = std::collections::BTreeMap<String, Vec<FieldValue>>;
