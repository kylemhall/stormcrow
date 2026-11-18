use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{MatchedPath, Request};
use axum::http::{HeaderName, HeaderValue, header};
use axum::middleware::{self, Next};
use axum::response::Response;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tower_http::request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer};
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;
use utoipa::OpenApi;
use utoipa_axum::router::OpenApiRouter;

use crate::auth::oidc::Oidc;
use crate::config::Config;
use crate::resolve::ZohoDesk;
use crate::{api, auth, web};

pub type SharedState = Arc<AppState>;

pub struct AppState {
    pub pool: PgPool,
    pub config: Config,
    pub oidc: Oidc,
    pub zoho: ZohoDesk,
}

impl AppState {
    pub fn new(pool: PgPool, config: Config) -> anyhow::Result<SharedState> {
        // Redirects are disabled so an identity provider or Zoho response can't
        // send the server to an address of its choosing
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .user_agent(concat!("stormcrow/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Arc::new(AppState { oidc: Oidc::new(&config, http.clone()), zoho: ZohoDesk::new(http), pool, config }))
    }
}

pub async fn connect(config: &Config) -> anyhow::Result<PgPool> {
    Ok(PgPoolOptions::new()
        .max_connections(config.database_max_connections)
        .acquire_timeout(Duration::from_secs(5))
        .connect_lazy(&config.database_url)?)
}

#[derive(OpenApi)]
#[openapi(
    info(title = "Stormcrow", description = "Personal GTD lists for ByWater Solutions staff"),
    components(schemas(crate::error::ErrorBody, crate::error::StaleBody)),
    modifiers(&SecuritySchemes),
)]
struct ApiDoc;

struct SecuritySchemes;

impl utoipa::Modify for SecuritySchemes {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        use utoipa::openapi::security::{ApiKey, ApiKeyValue, HttpAuthScheme, HttpBuilder, SecurityScheme};
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "session",
            SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::with_description(
                "__Host-stormcrow",
                "Set by signing in. Requests that change anything must also send the header 'X-Stormcrow: 1'.",
            ))),
        );
        components.add_security_scheme(
            "capture_token",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .description(Some("A personal capture token, only accepted by /api/v1/capture"))
                    .build(),
            ),
        );
    }
}

/// The API routes with their OpenAPI description.
pub fn api_router() -> OpenApiRouter<SharedState> {
    OpenApiRouter::with_openapi(ApiDoc::openapi()).nest("/api/v1", api::router())
}

/// The OpenAPI document for the API, as committed in openapi.json.
pub fn openapi_json() -> String {
    let (_, openapi) = api_router().split_for_parts();
    openapi.to_pretty_json().expect("the OpenAPI document serializes") + "\n"
}

pub fn router(state: SharedState) -> Router {
    let (api, _) = api_router().split_for_parts();
    let request_id = HeaderName::from_static("x-request-id");
    let mut routes = Router::new().merge(api).merge(auth::router()).merge(web::router());
    if state.config.secure_cookies() {
        // Only meaningful, and only safe to promise, when the public address is https
        routes = routes.layer(SetResponseHeaderLayer::if_not_present(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000"),
        ));
    }
    routes
        .layer(middleware::from_fn(record_metrics))
        .layer(middleware::from_fn_with_state(state.clone(), auth::csrf_guard))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(header::REFERRER_POLICY, HeaderValue::from_static("same-origin")))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; \
                 object-src 'none'; base-uri 'self'; frame-ancestors 'none'; form-action 'self'",
            ),
        ))
        .layer(TimeoutLayer::with_status_code(axum::http::StatusCode::REQUEST_TIMEOUT, Duration::from_secs(30)))
        .layer(PropagateRequestIdLayer::new(request_id.clone()))
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(crate::telemetry::make_span(state.config.trusted_proxies.clone()))
                .on_request(())
                .on_response(crate::telemetry::on_response),
        )
        .layer(SetRequestIdLayer::new(request_id, MakeRequestUuid))
        .with_state(state)
}

async fn record_metrics(request: Request, next: Next) -> Response {
    let started = std::time::Instant::now();
    let method = request.method().to_string();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|path| path.as_str().to_string())
        .unwrap_or_else(|| "unmatched".into());
    let response = next.run(request).await;
    let labels = [("method", method), ("route", route), ("status", response.status().as_u16().to_string())];
    metrics::counter!("http_requests_total", &labels).increment(1);
    metrics::histogram!("http_request_duration_seconds", &labels).record(started.elapsed().as_secs_f64());
    response
}
