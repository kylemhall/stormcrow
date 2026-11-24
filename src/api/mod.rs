pub mod capture;
pub mod field_defs;
pub mod links;
pub mod me;
pub mod submissions;
pub mod tasks;
pub mod transfer;

use axum::extract::DefaultBodyLimit;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::app::SharedState;

pub fn router() -> OpenApiRouter<SharedState> {
    OpenApiRouter::new()
        .routes(routes!(me::get_me))
        .routes(routes!(tasks::list_tasks, tasks::create_task))
        .routes(routes!(tasks::get_task, tasks::update_task, tasks::delete_task))
        .routes(routes!(tasks::move_task))
        .routes(routes!(field_defs::get_fields, field_defs::put_fields))
        .routes(routes!(links::resolve_link))
        .routes(routes!(links::get_zoho, links::put_zoho, links::delete_zoho))
        .routes(routes!(links::test_zoho))
        .routes(routes!(links::put_zoho_sync))
        .routes(routes!(links::sync_zoho))
        .routes(routes!(submissions::list_people))
        .routes(routes!(submissions::create_submission))
        .routes(routes!(submissions::list_sent))
        .routes(routes!(capture::list_tokens, capture::create_token))
        .routes(routes!(capture::delete_token))
        .routes(routes!(capture::capture))
        .routes(routes!(transfer::export))
        .merge(
            OpenApiRouter::new()
                .routes(routes!(transfer::import))
                .layer(DefaultBodyLimit::max(transfer::MAX_UPLOAD_BYTES))
                .layer(tower::limit::ConcurrencyLimitLayer::new(transfer::MAX_CONCURRENT_IMPORTS)),
        )
}
