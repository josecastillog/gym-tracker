pub mod dto;
pub mod routes;

use std::{iter::once, sync::Arc};

use axum::{
    Router,
    http::{HeaderName, header::AUTHORIZATION},
    middleware,
    routing::{delete, get, patch, post},
};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
};
use tokio_util::sync::CancellationToken;
use tower_http::{
    limit::RequestBodyLimitLayer,
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    sensitive_headers::SetSensitiveHeadersLayer,
    trace::TraceLayer,
};

use crate::{
    api::routes::AppState,
    auth::{AuthMiddlewareState, SCOPE_API, SCOPE_MCP, require_bearer_auth},
    config::{AllowedHostsConfig, OidcConfig},
    mcp::server::GymMcpServer,
    oauth::build_oauth_router,
    repo::GymRepository,
};

const MAX_BODY_BYTES: usize = 1024 * 1024; // 1 MiB

pub fn build_router(
    repo: Arc<dyn GymRepository>,
    allowed_hosts: AllowedHostsConfig,
    cancellation_token: CancellationToken,
) -> Router {
    build_router_with_oidc(
        repo,
        allowed_hosts,
        OidcConfig::default(),
        cancellation_token,
    )
}

pub fn build_router_with_oidc(
    repo: Arc<dyn GymRepository>,
    allowed_hosts: AllowedHostsConfig,
    oidc_config: OidcConfig,
    cancellation_token: CancellationToken,
) -> Router {
    let app_state = AppState { repo: repo.clone() };

    let api_auth_state = AuthMiddlewareState {
        repo: repo.clone(),
        required_scope: SCOPE_API,
    };
    let mcp_auth_state = AuthMiddlewareState {
        repo: repo.clone(),
        required_scope: SCOPE_MCP,
    };

    let api_v1 = Router::new()
        .route("/me", get(routes::get_me))
        .route("/plan", get(routes::get_active_plan))
        .route("/plans", get(routes::list_plans))
        .route("/plans/{plan_id}/activate", post(routes::activate_plan))
        .route("/plans/{plan_id}", delete(routes::delete_plan))
        .route("/plans/import", post(routes::import_plan))
        .route("/plans/days/{day_id}", delete(routes::delete_plan_day))
        .route(
            "/plans/days/{day_id}/exercises",
            post(routes::add_exercise_to_day),
        )
        .route(
            "/plans/days/{day_id}/exercises/{prescribed_id}",
            patch(routes::replace_exercise_in_day),
        )
        .route("/exercises", get(routes::list_exercises))
        .route("/sessions", get(routes::list_sessions))
        .route("/sessions/sync", post(routes::sync_sessions))
        .route("/sessions/{session_id}", delete(routes::delete_session))
        .route(
            "/tokens",
            get(routes::list_tokens).post(routes::create_token),
        )
        .route("/tokens/{token_id}", delete(routes::revoke_token))
        .route("/auth/logout", post(routes::logout))
        .route("/account", delete(routes::delete_account))
        .layer(middleware::from_fn_with_state(
            api_auth_state,
            require_bearer_auth,
        ));

    let mut mcp_config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_cancellation_token(cancellation_token);

    mcp_config = match allowed_hosts {
        AllowedHostsConfig::LoopbackOnly => mcp_config,
        AllowedHostsConfig::Any => mcp_config.disable_allowed_hosts(),
        AllowedHostsConfig::Explicit(hosts) => mcp_config.with_allowed_hosts(hosts),
    };

    let mcp_repo = repo.clone();
    let mcp_service: StreamableHttpService<GymMcpServer, NeverSessionManager> =
        StreamableHttpService::new(
            move || Ok(GymMcpServer::new(mcp_repo.clone())),
            Default::default(),
            mcp_config,
        );

    let mcp_router =
        Router::new()
            .route_service("/mcp", mcp_service)
            .layer(middleware::from_fn_with_state(
                mcp_auth_state,
                require_bearer_auth,
            ));

    let oauth_router = build_oauth_router(repo.clone(), oidc_config);

    let request_id_header = HeaderName::from_static("x-request-id");

    Router::new()
        .route("/healthz", get(routes::healthz))
        .route("/readyz", get(routes::readyz))
        .nest("/api/v1", api_v1)
        .merge(mcp_router)
        .with_state(app_state)
        .merge(oauth_router)
        .layer(RequestBodyLimitLayer::new(MAX_BODY_BYTES))
        .layer(TraceLayer::new_for_http())
        .layer(SetSensitiveHeadersLayer::new(once(AUTHORIZATION)))
        .layer(PropagateRequestIdLayer::new(request_id_header.clone()))
        .layer(SetRequestIdLayer::new(request_id_header, MakeRequestUuid))
}
