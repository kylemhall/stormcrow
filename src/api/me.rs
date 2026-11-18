use axum::Json;
use axum::extract::State;
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::SharedState;
use crate::auth::CurrentUser;
use crate::error::{AppResult, ErrorBody};
use crate::model::Priority;

#[derive(Serialize, ToSchema)]
pub struct PriorityInfo {
    key: Priority,
    label: &'static str,
}

#[derive(Serialize, ToSchema)]
pub struct Me {
    id: Uuid,
    name: String,
    email: String,
    /// The shared Siri Shortcut to install, when one is configured.
    siri_shortcut_url: Option<String>,
    /// Every priority from low to high, with the label to show for it.
    priorities: Vec<PriorityInfo>,
}

/// The signed-in user. A 401 here means "show the sign-in button".
#[utoipa::path(get, path = "/me", tag = "account", security(("session" = [])),
    responses((status = 200, body = Me), (status = 401, body = ErrorBody)))]
pub async fn get_me(State(state): State<SharedState>, user: CurrentUser) -> AppResult<Json<Me>> {
    Ok(Json(Me {
        id: user.id,
        name: user.name,
        email: user.email,
        siri_shortcut_url: state.config.siri_shortcut_url.clone(),
        priorities: Priority::ALL.iter().map(|p| PriorityInfo { key: *p, label: p.label() }).collect(),
    }))
}
