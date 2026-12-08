use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, Ordering},
    },
    time::{Duration as StdDuration, Instant},
};

use axum::{
    Form, Json, Router,
    extract::{Query, State},
    http::{
        HeaderMap, HeaderValue, StatusCode,
        header::{
            ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS,
            ACCESS_CONTROL_ALLOW_ORIGIN, AUTHORIZATION, CACHE_CONTROL, CONTENT_SECURITY_POLICY,
            CONTENT_TYPE, HOST, LOCATION, PRAGMA, RETRY_AFTER,
        },
    },
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD as BASE64_STD, URL_SAFE_NO_PAD},
};
use chrono::{Duration, Utc};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    auth::{
        SCOPE_API, SCOPE_MCP, generate_token, hash_token,
        oidc::{
            APPLE_AUTH_URL, GOOGLE_AUTH_URL, OidcVerifier, VerifiedOidcClaims, oidc_state_expiry,
        },
    },
    config::OidcConfig,
    domain::models::{
        OAuthAuthorizationCode, OAuthClient, OAuthRefreshToken, OidcIdentityInput, OidcLoginState,
        User,
    },
    error::AppError,
    repo::GymRepository,
};

const AUTH_CODE_TTL_MINUTES: i64 = 5;
const ACCESS_TOKEN_TTL_SECONDS: i64 = 86_400; // 24 hours
const REFRESH_TOKEN_TTL_DAYS: i64 = 90;
const PRUNE_INTERVAL_SECONDS: i64 = 600; // Opportunistically prune at most once per 10 minutes

const REGISTER_RATE_LIMIT: (u32, StdDuration) = (10, StdDuration::from_secs(900));
const AUTHORIZE_RATE_LIMIT: (u32, StdDuration) = (15, StdDuration::from_secs(300));
const TOKEN_RATE_LIMIT: (u32, StdDuration) = (30, StdDuration::from_secs(300));
const AUTH_RATE_LIMIT: (u32, StdDuration) = (20, StdDuration::from_secs(300));

const OIDC_STATE_TTL_MINUTES: i64 = 10;
const MOBILE_EXCHANGE_TTL_MINUTES: i64 = 2;

#[derive(Default)]
struct RateLimiter {
    buckets: Mutex<HashMap<String, (u32, Instant)>>,
}

impl RateLimiter {
    /// Returns `Ok(())` if allowed, or `Err(retry_after_secs)` if rate-limited.
    fn check(&self, key: &str, max_requests: u32, window: StdDuration) -> Result<(), u64> {
        let now = Instant::now();
        let mut guard = self.buckets.lock().unwrap();

        if guard.len() > 2048 {
            guard.retain(|_, (_, reset_at)| *reset_at > now);
        }

        let entry = guard.entry(key.to_string()).or_insert((0, now + window));

        if now >= entry.1 {
            *entry = (1, now + window);
            return Ok(());
        }

        if entry.0 >= max_requests {
            let remaining = entry.1.saturating_duration_since(now).as_secs().max(1);
            return Err(remaining);
        }

        entry.0 += 1;
        Ok(())
    }
}

#[derive(Clone)]
pub struct OAuthState {
    pub repo: Arc<dyn GymRepository>,
    pub oidc: OidcVerifier,
    rate_limiter: Arc<RateLimiter>,
    last_prune_unix: Arc<AtomicI64>,
}

pub fn build_oauth_router(repo: Arc<dyn GymRepository>, oidc_config: OidcConfig) -> Router {
    let state = OAuthState {
        repo,
        oidc: OidcVerifier::new(oidc_config),
        rate_limiter: Arc::new(RateLimiter::default()),
        last_prune_unix: Arc::new(AtomicI64::new(0)),
    };

    Router::new()
        .route(
            "/.well-known/oauth-protected-resource",
            get(protected_resource_metadata).options(cors_preflight),
        )
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(protected_resource_metadata).options(cors_preflight),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(authorization_server_metadata).options(cors_preflight),
        )
        .route(
            "/.well-known/openid-configuration",
            get(authorization_server_metadata).options(cors_preflight),
        )
        .route(
            "/oauth/register",
            post(register_client).options(cors_preflight),
        )
        .route("/oauth/authorize", get(authorize_get).post(authorize_post))
        .route("/oauth/token", post(token_exchange).options(cors_preflight))
        // Multi-user OIDC & native iOS sign-in endpoints
        .route("/auth/providers", get(auth_providers))
        .route("/auth/apple", post(auth_apple_native))
        .route("/auth/exchange", post(auth_mobile_exchange))
        .route("/auth/mobile/google/start", get(mobile_google_start))
        .route("/auth/oidc/google/callback", get(oidc_google_callback))
        .route("/auth/oidc/apple/callback", post(oidc_apple_callback))
        .with_state(state)
}

/// Resolves the canonical public origin (`https://host` or `http://localhost:port`)
/// from proxy headers (`X-Forwarded-Proto`, `X-Forwarded-Host`) or `Host`.
pub fn resolve_public_origin(headers: &HeaderMap) -> String {
    if let Ok(explicit) = std::env::var("PUBLIC_BASE_URL") {
        let trimmed = explicit.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    let host = first_header_value(headers, "x-forwarded-host")
        .or_else(|| first_header_value(headers, HOST.as_str()))
        .unwrap_or_else(|| "localhost:8080".to_string());

    let proto = first_header_value(headers, "x-forwarded-proto").unwrap_or_else(|| {
        let lower = host.to_ascii_lowercase();
        if lower.starts_with("localhost")
            || lower.starts_with("127.0.0.1")
            || lower.starts_with("[::1]")
        {
            "http".to_string()
        } else {
            "https".to_string()
        }
    });

    format!("{proto}://{host}")
}

fn first_header_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| raw.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn with_cors(mut resp: Response) -> Response {
    let headers = resp.headers_mut();
    headers.insert(ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    headers.insert(
        ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    headers.insert(
        ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(
            "Authorization, Content-Type, Accept, MCP-Protocol-Version, Mcp-Session-Id",
        ),
    );
    resp
}

async fn cors_preflight() -> Response {
    with_cors(StatusCode::NO_CONTENT.into_response())
}

#[derive(Serialize)]
struct ProtectedResourceMetadata {
    resource: String,
    authorization_servers: Vec<String>,
    scopes_supported: Vec<&'static str>,
    bearer_methods_supported: Vec<&'static str>,
    resource_name: &'static str,
}

async fn protected_resource_metadata(headers: HeaderMap) -> Response {
    let origin = resolve_public_origin(&headers);
    let body = ProtectedResourceMetadata {
        resource: format!("{origin}/mcp"),
        authorization_servers: vec![origin],
        scopes_supported: vec![SCOPE_MCP],
        bearer_methods_supported: vec!["header"],
        resource_name: "PlainSets MCP",
    };
    with_cors((StatusCode::OK, Json(body)).into_response())
}

#[derive(Serialize)]
struct AuthorizationServerMetadata {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    registration_endpoint: String,
    response_types_supported: Vec<&'static str>,
    response_modes_supported: Vec<&'static str>,
    grant_types_supported: Vec<&'static str>,
    token_endpoint_auth_methods_supported: Vec<&'static str>,
    code_challenge_methods_supported: Vec<&'static str>,
    scopes_supported: Vec<&'static str>,
}

async fn authorization_server_metadata(headers: HeaderMap) -> Response {
    let origin = resolve_public_origin(&headers);
    let body = AuthorizationServerMetadata {
        issuer: origin.clone(),
        authorization_endpoint: format!("{origin}/oauth/authorize"),
        token_endpoint: format!("{origin}/oauth/token"),
        registration_endpoint: format!("{origin}/oauth/register"),
        response_types_supported: vec!["code"],
        response_modes_supported: vec!["query"],
        grant_types_supported: vec!["authorization_code", "refresh_token"],
        token_endpoint_auth_methods_supported: vec![
            "none",
            "client_secret_post",
            "client_secret_basic",
        ],
        code_challenge_methods_supported: vec!["S256"],
        scopes_supported: vec![SCOPE_MCP],
    };
    with_cors((StatusCode::OK, Json(body)).into_response())
}

#[derive(Debug, Deserialize)]
struct DynamicClientRegistrationRequest {
    client_name: Option<String>,
    redirect_uris: Vec<String>,
    grant_types: Option<Vec<String>>,
    response_types: Option<Vec<String>>,
    token_endpoint_auth_method: Option<String>,
    scope: Option<String>,
}

#[derive(Debug, Serialize)]
struct DynamicClientRegistrationResponse {
    client_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_secret: Option<String>,
    client_id_issued_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_secret_expires_at: Option<i64>,
    client_name: String,
    redirect_uris: Vec<String>,
    grant_types: Vec<String>,
    response_types: Vec<String>,
    token_endpoint_auth_method: String,
    scope: String,
}

async fn register_client(
    State(state): State<OAuthState>,
    headers: HeaderMap,
    Json(req): Json<DynamicClientRegistrationRequest>,
) -> Response {
    if let Err(resp) = enforce_rate_limit(&state, &headers, "register", REGISTER_RATE_LIMIT) {
        return resp;
    }

    if req.redirect_uris.is_empty() || req.redirect_uris.len() > 20 {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_redirect_uri",
            "redirect_uris must contain between 1 and 20 valid URIs",
        );
    }

    for uri in &req.redirect_uris {
        if !is_valid_redirect_uri(uri) {
            return oauth_error(
                StatusCode::BAD_REQUEST,
                "invalid_redirect_uri",
                &format!("Redirect URI `{uri}` must use https:// or localhost http://"),
            );
        }
    }

    let auth_method = req
        .token_endpoint_auth_method
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("none")
        .to_string();

    if !matches!(
        auth_method.as_str(),
        "none" | "client_secret_post" | "client_secret_basic"
    ) {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_client_metadata",
            "Unsupported token_endpoint_auth_method",
        );
    }

    let grant_types = req
        .grant_types
        .filter(|g| !g.is_empty())
        .unwrap_or_else(|| {
            vec![
                "authorization_code".to_string(),
                "refresh_token".to_string(),
            ]
        });
    if !grant_types.iter().any(|g| g == "authorization_code") {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_client_metadata",
            "grant_types must include authorization_code",
        );
    }

    let response_types = req
        .response_types
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| vec!["code".to_string()]);
    if !response_types.iter().any(|r| r == "code") {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_client_metadata",
            "response_types must include code",
        );
    }

    let client_name = req
        .client_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("MCP Client")
        .chars()
        .take(120)
        .collect::<String>();

    let scope = req
        .scope
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(SCOPE_MCP)
        .to_string();

    let client_id = generate_prefixed_secret("gt_client_");
    let (raw_secret, secret_hash, secret_expires_at) = if auth_method == "none" {
        (None, None, None)
    } else {
        let secret = generate_prefixed_secret("gt_secret_");
        let hashed = hash_token(&secret);
        (Some(secret), Some(hashed), Some(0))
    };

    let now = Utc::now();
    let client = OAuthClient {
        client_id: client_id.clone(),
        client_secret_hash: secret_hash,
        client_name: client_name.clone(),
        redirect_uris: req.redirect_uris.clone(),
        grant_types: grant_types.clone(),
        response_types: response_types.clone(),
        token_endpoint_auth_method: auth_method.clone(),
        scope: scope.clone(),
        created_at: now,
    };

    if let Err(err) = state.repo.create_oauth_client(&client).await {
        tracing::error!(error = %err, "Failed to persist OAuth client");
        return oauth_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "Failed to register OAuth client",
        );
    }

    tracing::info!(
        client_id = %client.client_id,
        client_name = %client.client_name,
        auth_method = %client.token_endpoint_auth_method,
        "Registered OAuth client"
    );

    let resp = DynamicClientRegistrationResponse {
        client_id,
        client_secret: raw_secret,
        client_id_issued_at: now.timestamp(),
        client_secret_expires_at: secret_expires_at,
        client_name,
        redirect_uris: req.redirect_uris,
        grant_types,
        response_types,
        token_endpoint_auth_method: auth_method,
        scope,
    };

    with_cors((StatusCode::CREATED, Json(resp)).into_response())
}

#[derive(Debug, Deserialize)]
struct AuthorizeQuery {
    response_type: Option<String>,
    client_id: Option<String>,
    redirect_uri: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    state: Option<String>,
    scope: Option<String>,
    resource: Option<String>,
}

async fn authorize_get(
    State(state): State<OAuthState>,
    Query(params): Query<AuthorizeQuery>,
) -> Response {
    let validated = match validate_authorize_params(
        &state,
        params.response_type.as_deref(),
        params.client_id.as_deref(),
        params.redirect_uri.as_deref(),
        params.code_challenge.as_deref(),
        params.code_challenge_method.as_deref(),
        params.state.as_deref(),
        params.scope.as_deref(),
        params.resource.as_deref(),
    )
    .await
    {
        Ok(v) => v,
        Err(resp) => return resp,
    };

    render_authorize_page(StatusCode::OK, &validated, state.oidc.config(), None)
}

#[derive(Debug, Deserialize)]
struct AuthorizeForm {
    response_type: Option<String>,
    client_id: Option<String>,
    redirect_uri: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    state: Option<String>,
    scope: Option<String>,
    resource: Option<String>,
    access_key: Option<String>,
    action: Option<String>,
}

async fn authorize_post(
    State(state): State<OAuthState>,
    headers: HeaderMap,
    Form(form): Form<AuthorizeForm>,
) -> Response {
    if let Err(resp) = enforce_rate_limit(&state, &headers, "authorize", AUTHORIZE_RATE_LIMIT) {
        return resp;
    }

    let validated = match validate_authorize_params(
        &state,
        form.response_type.as_deref(),
        form.client_id.as_deref(),
        form.redirect_uri.as_deref(),
        form.code_challenge.as_deref(),
        form.code_challenge_method.as_deref(),
        form.state.as_deref(),
        form.scope.as_deref(),
        form.resource.as_deref(),
    )
    .await
    {
        Ok(v) => v,
        Err(resp) => return resp,
    };

    if form.action.as_deref() == Some("deny") {
        let mut pairs = vec![
            ("error", "access_denied"),
            (
                "error_description",
                "The user denied the authorization request",
            ),
        ];
        if let Some(ref st) = validated.state {
            pairs.push(("state", st.as_str()));
        }
        return redirect_with_query(&validated.redirect_uri, &pairs);
    }

    if matches!(form.action.as_deref(), Some("google") | Some("apple")) {
        let provider = form.action.as_deref().unwrap_or("google");
        return start_mcp_oidc_redirect(&state, &headers, &validated, provider).await;
    }

    let raw_key = form.access_key.as_deref().map(str::trim).unwrap_or("");
    if raw_key.is_empty() {
        return render_authorize_page(
            StatusCode::UNAUTHORIZED,
            &validated,
            state.oidc.config(),
            Some("Please sign in or paste your MCP Bearer Token to approve this connection."),
        );
    }

    let key_hash = hash_token(raw_key);
    let token_record = match state.repo.verify_api_token(&key_hash).await {
        Ok(Some(rec)) if rec.scopes.iter().any(|s| s == SCOPE_MCP || s == "*") => rec,
        Ok(_) => {
            return render_authorize_page(
                StatusCode::UNAUTHORIZED,
                &validated,
                state.oidc.config(),
                Some("Invalid MCP Bearer Token. Use your bootstrap-mcp-token (mcp scope)."),
            );
        }
        Err(err) => {
            tracing::error!(error = %err, "Failed to verify MCP access key during OAuth authorize");
            return render_authorize_page(
                StatusCode::INTERNAL_SERVER_ERROR,
                &validated,
                state.oidc.config(),
                Some("Temporary server error while verifying token. Please try again."),
            );
        }
    };

    issue_mcp_auth_code_redirect(&state, &validated, token_record.user_id).await
}

async fn issue_mcp_auth_code_redirect(
    state: &OAuthState,
    validated: &ValidatedAuthorizeRequest,
    user_id: Uuid,
) -> Response {
    let raw_code = generate_prefixed_secret("gt_code_");
    let now = Utc::now();
    let auth_code = OAuthAuthorizationCode {
        code_hash: hash_token(&raw_code),
        client_id: validated.client.client_id.clone(),
        user_id,
        redirect_uri: validated.redirect_uri.clone(),
        code_challenge: validated.code_challenge.clone(),
        code_challenge_method: "S256".to_string(),
        scope: SCOPE_MCP.to_string(),
        resource: validated.resource.clone(),
        expires_at: now + Duration::minutes(AUTH_CODE_TTL_MINUTES),
        used_at: None,
        created_at: now,
    };

    if let Err(err) = state.repo.create_oauth_auth_code(&auth_code).await {
        tracing::error!(error = %err, "Failed to persist OAuth authorization code");
        return render_authorize_page(
            StatusCode::INTERNAL_SERVER_ERROR,
            validated,
            state.oidc.config(),
            Some("Failed to issue authorization code. Please try again."),
        );
    }

    tracing::info!(
        client_id = %validated.client.client_id,
        client_name = %validated.client.client_name,
        %user_id,
        "Issued OAuth authorization code"
    );

    let mut pairs = vec![("code", raw_code.as_str())];
    if let Some(ref st) = validated.state {
        pairs.push(("state", st.as_str()));
    }
    redirect_with_query(&validated.redirect_uri, &pairs)
}

struct ValidatedAuthorizeRequest {
    client: OAuthClient,
    redirect_uri: String,
    code_challenge: String,
    state: Option<String>,
    scope: String,
    resource: Option<String>,
}

#[allow(clippy::too_many_arguments)]
async fn validate_authorize_params(
    state: &OAuthState,
    response_type: Option<&str>,
    client_id: Option<&str>,
    redirect_uri: Option<&str>,
    code_challenge: Option<&str>,
    code_challenge_method: Option<&str>,
    oauth_state: Option<&str>,
    scope: Option<&str>,
    resource: Option<&str>,
) -> Result<ValidatedAuthorizeRequest, Response> {
    let client_id = client_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            oauth_error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "Missing client_id",
            )
        })?;

    let client = match state.repo.get_oauth_client(client_id).await {
        Ok(Some(c)) => c,
        Ok(None) => {
            return Err(oauth_error(
                StatusCode::BAD_REQUEST,
                "unauthorized_client",
                "Unknown client_id. Register via /oauth/register first.",
            ));
        }
        Err(err) => {
            tracing::error!(error = %err, "Failed to look up OAuth client");
            return Err(oauth_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "Database error looking up OAuth client",
            ));
        }
    };

    let redirect_uri = redirect_uri
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            oauth_error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "Missing redirect_uri",
            )
        })?;

    if !client.redirect_uris.iter().any(|u| u == redirect_uri) {
        return Err(oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_redirect_uri",
            "redirect_uri does not match registered client redirect_uris",
        ));
    }

    let oauth_state = oauth_state
        .map(ToString::to_string)
        .filter(|s| !s.is_empty());

    // After client_id and redirect_uri are verified, protocol errors redirect to redirect_uri.
    if response_type.map(str::trim) != Some("code") {
        let mut pairs = vec![
            ("error", "unsupported_response_type"),
            ("error_description", "response_type must be code"),
        ];
        if let Some(ref st) = oauth_state {
            pairs.push(("state", st.as_str()));
        }
        return Err(redirect_with_query(redirect_uri, &pairs));
    }

    let code_challenge = code_challenge
        .map(str::trim)
        .filter(|s| s.len() >= 43 && s.len() <= 128)
        .ok_or_else(|| {
            let mut pairs = vec![
                ("error", "invalid_request"),
                ("error_description", "PKCE code_challenge is required"),
            ];
            if let Some(ref st) = oauth_state {
                pairs.push(("state", st.as_str()));
            }
            redirect_with_query(redirect_uri, &pairs)
        })?;

    if code_challenge_method.map(str::trim) != Some("S256") {
        let mut pairs = vec![
            ("error", "invalid_request"),
            ("error_description", "code_challenge_method must be S256"),
        ];
        if let Some(ref st) = oauth_state {
            pairs.push(("state", st.as_str()));
        }
        return Err(redirect_with_query(redirect_uri, &pairs));
    }

    let scope = scope
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(SCOPE_MCP)
        .to_string();

    let resource = resource
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    Ok(ValidatedAuthorizeRequest {
        client,
        redirect_uri: redirect_uri.to_string(),
        code_challenge: code_challenge.to_string(),
        state: oauth_state,
        scope,
        resource,
    })
}

fn render_authorize_page(
    status: StatusCode,
    req: &ValidatedAuthorizeRequest,
    oidc: &OidcConfig,
    error_message: Option<&str>,
) -> Response {
    let client_name = html_escape(&req.client.client_name);
    let client_id = html_escape(&req.client.client_id);
    let redirect_uri = html_escape(&req.redirect_uri);
    let code_challenge = html_escape(&req.code_challenge);
    let state_val = html_escape(req.state.as_deref().unwrap_or(""));
    let scope_val = html_escape(&req.scope);
    let resource_val = html_escape(req.resource.as_deref().unwrap_or(""));

    let error_html = match error_message {
        Some(msg) => format!(r#"<div class="error">{}</div>"#, html_escape(msg)),
        None => String::new(),
    };

    let has_oidc = oidc.google_enabled() || oidc.apple_web_enabled();
    let mut oidc_buttons = String::new();
    if oidc.google_enabled() {
        oidc_buttons.push_str(
            r##"<button class="oidc-btn google" type="submit" name="action" value="google"><svg class="btn-icon" viewBox="0 0 24 24" aria-hidden="true"><path fill="#4285F4" d="M22.56 12.25c0-.78-.07-1.53-.2-2.25H12v4.26h5.92c-.26 1.37-1.04 2.53-2.21 3.31v2.77h3.57c2.08-1.92 3.28-4.74 3.28-8.09z"/><path fill="#34A853" d="M12 23c2.97 0 5.46-.98 7.28-2.66l-3.57-2.77c-.98.66-2.23 1.06-3.71 1.06-2.86 0-5.29-1.93-6.16-4.53H2.18v2.84C3.99 20.53 7.7 23 12 23z"/><path fill="#FBBC05" d="M5.84 14.09c-.22-.66-.35-1.36-.35-2.09s.13-1.43.35-2.09V7.07H2.18C1.43 8.55 1 10.22 1 12s.43 3.45 1.18 4.93l2.85-2.22.81-.62z"/><path fill="#EA4335" d="M12 5.38c1.62 0 3.06.56 4.21 1.64l3.15-3.15C17.45 2.09 14.97 1 12 1 7.7 1 3.99 3.47 2.18 7.07l3.66 2.84c.87-2.6 3.3-4.53 6.16-4.53z"/></svg><span>Continue with Google</span></button>"##,
        );
    }
    if oidc.apple_web_enabled() {
        oidc_buttons.push_str(
            r#"<button class="oidc-btn apple" type="submit" name="action" value="apple"><svg class="btn-icon" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M17.05 20.28c-.98.95-2.05.8-3.08.35-1.09-.46-2.09-.48-3.24 0-1.44.62-2.2.44-3.06-.35C2.79 15.25 3.51 7.59 9.05 7.31c1.35.07 2.29.74 3.08.8 1.18-.24 2.31-.93 3.57-.84 1.51.12 2.65.72 3.4 1.8-3.12 1.87-2.38 5.98.48 7.13-.57 1.5-1.31 2.99-2.54 4.09zM12.03 7.25c-.15-2.23 1.66-4.07 3.74-4.25.29 2.58-2.34 4.5-3.74 4.25z"/></svg><span>Continue with Apple</span></button>"#,
        );
    }

    let auth_controls_html = if has_oidc {
        format!(
            r#"<div class="oidc-stack">{oidc_buttons}</div>
      <button class="cancel" type="submit" name="action" value="deny">Cancel</button>"#
        )
    } else {
        r#"<label for="access_key">Access Token</label>
      <input id="access_key" name="access_key" type="password" placeholder="gt_live_..." autocomplete="current-password" autofocus />
      <div class="actions">
        <button class="approve" type="submit" name="action" value="approve">Approve &amp; Connect</button>
        <button class="deny" type="submit" name="action" value="deny">Cancel</button>
      </div>"#
            .to_string()
    };

    let html = format!(
        r##"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Authorize {client_name} · PlainSets</title>
  <style>
    :root {{ color-scheme: dark; }}
    * {{ box-sizing: border-box; }}
    body {{
      margin: 0;
      min-height: 100vh;
      display: flex;
      align-items: center;
      justify-content: center;
      padding: 24px 16px;
      background: radial-gradient(circle at top, #17171c 0%, #0a0a0c 60%);
      color: #f4f1ea;
      font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", "Segoe UI", Roboto, sans-serif;
      -webkit-font-smoothing: antialiased;
    }}
    .card {{
      width: 100%;
      max-width: 420px;
      background: #161619;
      border: 1px solid rgba(255, 255, 255, 0.09);
      border-radius: 22px;
      padding: 32px 26px 26px;
      box-shadow: 0 24px 60px rgba(0, 0, 0, 0.55);
    }}
    .brand {{
      display: flex;
      flex-direction: column;
      align-items: center;
      text-align: center;
      margin-bottom: 22px;
    }}
    .logo-wrap {{
      width: 58px;
      height: 58px;
      border-radius: 15px;
      background: radial-gradient(circle at 50% 45%, #202026 0%, #101012 100%);
      border: 1px solid rgba(255, 255, 255, 0.12);
      display: flex;
      align-items: center;
      justify-content: center;
      box-shadow: 0 8px 24px rgba(0, 0, 0, 0.45);
      margin-bottom: 12px;
    }}
    .logo-wrap svg {{
      width: 44px;
      height: 44px;
      display: block;
    }}
    .brand-name {{
      font-size: 13px;
      font-weight: 700;
      letter-spacing: 0.06em;
      text-transform: uppercase;
      color: #ff6b1f;
      margin-bottom: 8px;
    }}
    h1 {{
      margin: 0 0 8px;
      font-size: 24px;
      font-weight: 700;
      letter-spacing: -0.02em;
      line-height: 1.2;
      color: #f4f1ea;
    }}
    .subtitle {{
      margin: 0;
      font-size: 14px;
      line-height: 1.5;
      color: #a1a1aa;
    }}
    .subtitle strong {{
      color: #f4f1ea;
      font-weight: 600;
    }}
    .perms {{
      background: #101013;
      border: 1px solid rgba(255, 255, 255, 0.07);
      border-radius: 14px;
      padding: 15px 16px;
      margin-bottom: 22px;
    }}
    .perms-title {{
      font-size: 12px;
      font-weight: 600;
      letter-spacing: 0.02em;
      color: #a1a1aa;
      margin: 0 0 11px;
    }}
    .perms ul {{
      list-style: none;
      margin: 0;
      padding: 0;
      display: flex;
      flex-direction: column;
      gap: 9px;
    }}
    .perms li {{
      display: flex;
      align-items: flex-start;
      gap: 10px;
      font-size: 13.5px;
      line-height: 1.4;
      color: #e4e4e7;
    }}
    .check {{
      width: 16px;
      height: 16px;
      flex-shrink: 0;
      margin-top: 1px;
      color: #ff6b1f;
    }}
    .oidc-stack {{
      display: flex;
      flex-direction: column;
      gap: 10px;
      margin-bottom: 10px;
    }}
    .oidc-btn {{
      width: 100%;
      display: inline-flex;
      align-items: center;
      justify-content: center;
      gap: 10px;
      padding: 13px 16px;
      border-radius: 13px;
      font-size: 15px;
      font-weight: 600;
      cursor: pointer;
      border: none;
      transition: transform 0.08s ease, opacity 0.15s ease, background-color 0.15s ease;
    }}
    .oidc-btn:active {{ transform: scale(0.99); }}
    .oidc-btn.google {{
      background: #ffffff;
      color: #111113;
      box-shadow: 0 2px 10px rgba(0, 0, 0, 0.25);
    }}
    .oidc-btn.google:hover {{ background: #f4f4f5; }}
    .oidc-btn.apple {{
      background: #000000;
      color: #ffffff;
      border: 1px solid rgba(255, 255, 255, 0.18);
    }}
    .oidc-btn.apple:hover {{ background: #141416; }}
    .btn-icon {{
      width: 18px;
      height: 18px;
      flex-shrink: 0;
      display: block;
    }}
    .cancel {{
      width: 100%;
      padding: 11px 14px;
      border-radius: 12px;
      font-size: 14px;
      font-weight: 500;
      cursor: pointer;
      border: none;
      background: transparent;
      color: #a1a1aa;
      transition: color 0.15s ease, background-color 0.15s ease;
    }}
    .cancel:hover {{
      color: #f4f1ea;
      background: rgba(255, 255, 255, 0.05);
    }}
    label {{
      display: block;
      font-size: 13px;
      font-weight: 600;
      margin-bottom: 6px;
      color: #e4e4e7;
    }}
    input[type="password"] {{
      width: 100%;
      padding: 12px 14px;
      border-radius: 12px;
      border: 1px solid #3a3a3c;
      background: #101013;
      color: #fff;
      font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
      font-size: 13px;
      margin-bottom: 14px;
    }}
    input[type="password"]:focus {{
      outline: none;
      border-color: #ff6b1f;
    }}
    .error {{
      background: rgba(239, 68, 68, 0.14);
      border: 1px solid rgba(239, 68, 68, 0.4);
      color: #fca5a5;
      border-radius: 12px;
      padding: 10px 12px;
      font-size: 13px;
      margin-bottom: 16px;
      text-align: center;
    }}
    .actions {{ display: flex; flex-direction: row-reverse; gap: 10px; }}
    .actions button {{
      flex: 1;
      padding: 12px 14px;
      border-radius: 12px;
      font-size: 14px;
      font-weight: 600;
      cursor: pointer;
      border: none;
    }}
    .approve {{ background: #ff6b1f; color: #111113; }}
    .deny {{ background: #27272a; color: #e4e4e7; }}
    .footer {{
      margin: 18px 0 0;
      padding-top: 16px;
      border-top: 1px solid rgba(255, 255, 255, 0.07);
      text-align: center;
      font-size: 12px;
      line-height: 1.5;
      color: #71717a;
    }}
    .footer a {{
      color: #a1a1aa;
      text-decoration: underline;
      text-underline-offset: 2px;
    }}
    .footer a:hover {{ color: #f4f1ea; }}
  </style>
</head>
<body>
  <main class="card">
    <header class="brand">
      <div class="logo-wrap" aria-hidden="true">
        <svg viewBox="0 0 64 64" fill="none">
          <rect x="8.2" y="25.5" width="3.8" height="13" rx="1.9" fill="#ff6b1f"/>
          <rect x="13.2" y="22.2" width="4" height="19.6" rx="2" fill="#ff6b1f"/>
          <rect x="18.5" y="19" width="4.2" height="26" rx="2.1" fill="#f4f1ea"/>
          <rect x="23.8" y="29.2" width="16.4" height="5.6" rx="1" fill="#f4f1ea"/>
          <rect x="41.3" y="19" width="4.2" height="26" rx="2.1" fill="#f4f1ea"/>
          <rect x="46.8" y="22.2" width="4" height="19.6" rx="2" fill="#ff6b1f"/>
          <rect x="52" y="25.5" width="3.8" height="13" rx="1.9" fill="#ff6b1f"/>
        </svg>
      </div>
      <div class="brand-name">PlainSets</div>
      <h1>Connect {client_name}</h1>
      <p class="subtitle">Sign in to connect <strong>{client_name}</strong> to your PlainSets workout log.</p>
    </header>

    <section class="perms" aria-label="Permissions">
      <p class="perms-title">What {client_name} will be able to do</p>
      <ul>
        <li>
          <svg class="check" viewBox="0 0 20 20" fill="none" aria-hidden="true"><path d="M16.25 5.75L8.25 13.75L4.5 10" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/></svg>
          <span>View your workout plans, exercises, and logged sets</span>
        </li>
        <li>
          <svg class="check" viewBox="0 0 20 20" fill="none" aria-hidden="true"><path d="M16.25 5.75L8.25 13.75L4.5 10" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/></svg>
          <span>Analyze progress and suggest weight increases</span>
        </li>
        <li>
          <svg class="check" viewBox="0 0 20 20" fill="none" aria-hidden="true"><path d="M16.25 5.75L8.25 13.75L4.5 10" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/></svg>
          <span>Create or update workout splits when you ask</span>
        </li>
      </ul>
    </section>

    {error_html}

    <form method="post" action="/oauth/authorize">
      <input type="hidden" name="response_type" value="code" />
      <input type="hidden" name="client_id" value="{client_id}" />
      <input type="hidden" name="redirect_uri" value="{redirect_uri}" />
      <input type="hidden" name="code_challenge" value="{code_challenge}" />
      <input type="hidden" name="code_challenge_method" value="S256" />
      <input type="hidden" name="state" value="{state_val}" />
      <input type="hidden" name="scope" value="{scope_val}" />
      <input type="hidden" name="resource" value="{resource_val}" />
      {auth_controls_html}
    </form>

    <p class="footer">You can disconnect anytime from your assistant or PlainSets &middot; <a href="https://plainsets.com/privacy" target="_blank" rel="noopener noreferrer">Privacy Policy</a></p>
  </main>
</body>
</html>"##
    );

    let mut resp = (status, html).into_response();
    let headers = resp.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    // Note: Do not set `form-action 'self'` here — browsers enforce `form-action` on the
    // 302 redirect target of a form POST, which would block redirecting back to the external
    // OAuth client's callback URL.
    headers.insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'"),
    );
    headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
    resp
}

#[derive(Debug, Deserialize)]
struct TokenRequestForm {
    grant_type: String,
    code: Option<String>,
    redirect_uri: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
    code_verifier: Option<String>,
    refresh_token: Option<String>,
}

#[derive(Debug, Serialize)]
struct TokenResponseBody {
    access_token: String,
    token_type: &'static str,
    expires_in: i64,
    refresh_token: String,
    scope: &'static str,
}

async fn token_exchange(
    State(state): State<OAuthState>,
    headers: HeaderMap,
    Form(form): Form<TokenRequestForm>,
) -> Response {
    if let Err(resp) = enforce_rate_limit(&state, &headers, "token", TOKEN_RATE_LIMIT) {
        return resp;
    }

    let basic_creds = parse_basic_auth(&headers);
    let client_id = form
        .client_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| basic_creds.as_ref().map(|(id, _)| id.clone()));

    let client_secret = form
        .client_secret
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| basic_creds.map(|(_, secret)| secret));

    let Some(client_id) = client_id else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Missing client_id",
        );
    };

    let client = match state.repo.get_oauth_client(&client_id).await {
        Ok(Some(c)) => c,
        Ok(None) => {
            return oauth_error(
                StatusCode::UNAUTHORIZED,
                "invalid_client",
                "Unknown client_id",
            );
        }
        Err(err) => {
            tracing::error!(error = %err, "Failed to look up OAuth client during token exchange");
            return oauth_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "Database error",
            );
        }
    };

    if client.token_endpoint_auth_method != "none" {
        let valid_secret = match (&client.client_secret_hash, client_secret.as_deref()) {
            (Some(expected_hash), Some(raw)) => hash_token(raw) == *expected_hash,
            _ => false,
        };
        if !valid_secret {
            return oauth_error(
                StatusCode::UNAUTHORIZED,
                "invalid_client",
                "Invalid client credentials",
            );
        }
    }

    match form.grant_type.trim() {
        "authorization_code" => handle_authorization_code_grant(&state, &client, &form).await,
        "refresh_token" => handle_refresh_token_grant(&state, &client, &form).await,
        _ => oauth_error(
            StatusCode::BAD_REQUEST,
            "unsupported_grant_type",
            "Supported grant types are authorization_code and refresh_token",
        ),
    }
}

async fn handle_authorization_code_grant(
    state: &OAuthState,
    client: &OAuthClient,
    form: &TokenRequestForm,
) -> Response {
    let Some(raw_code) = form
        .code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_request", "Missing code");
    };
    let Some(redirect_uri) = form
        .redirect_uri
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Missing redirect_uri",
        );
    };
    let Some(code_verifier) = form
        .code_verifier
        .as_deref()
        .map(str::trim)
        .filter(|s| s.len() >= 43 && s.len() <= 128)
    else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Missing or invalid PKCE code_verifier",
        );
    };

    let stored = match state
        .repo
        .consume_oauth_auth_code(&hash_token(raw_code))
        .await
    {
        Ok(Some(c)) => c,
        Ok(None) => {
            return oauth_error(
                StatusCode::BAD_REQUEST,
                "invalid_grant",
                "Authorization code is invalid, expired, or already used",
            );
        }
        Err(err) => {
            tracing::error!(error = %err, "Failed to consume OAuth authorization code");
            return oauth_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "Database error",
            );
        }
    };

    if stored.client_id != client.client_id || stored.redirect_uri != redirect_uri {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "Authorization code does not match client_id or redirect_uri",
        );
    }

    if pkce_s256(code_verifier) != stored.code_challenge {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "PKCE code_verifier verification failed",
        );
    }

    issue_oauth_tokens(state, client, stored.user_id).await
}

async fn handle_refresh_token_grant(
    state: &OAuthState,
    client: &OAuthClient,
    form: &TokenRequestForm,
) -> Response {
    let Some(raw_refresh) = form
        .refresh_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Missing refresh_token",
        );
    };

    let stored = match state
        .repo
        .consume_oauth_refresh_token(&hash_token(raw_refresh))
        .await
    {
        Ok(Some(t)) => t,
        Ok(None) => {
            return oauth_error(
                StatusCode::BAD_REQUEST,
                "invalid_grant",
                "Refresh token is invalid, expired, or already rotated",
            );
        }
        Err(err) => {
            tracing::error!(error = %err, "Failed to consume OAuth refresh token");
            return oauth_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "Database error",
            );
        }
    };

    if stored.client_id != client.client_id {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "Refresh token does not belong to this client",
        );
    }

    issue_oauth_tokens(state, client, stored.user_id).await
}

async fn issue_oauth_tokens(state: &OAuthState, client: &OAuthClient, user_id: Uuid) -> Response {
    let now = Utc::now();
    let access_token = generate_token();
    let access_expires_at = now + Duration::seconds(ACCESS_TOKEN_TTL_SECONDS);

    let sanitized_name: String = client
        .client_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(24)
        .collect();
    let label = if sanitized_name.is_empty() {
        "mcp".to_string()
    } else {
        sanitized_name.to_ascii_lowercase()
    };
    let short_id = &Uuid::new_v4().simple().to_string()[..8];
    let token_name = format!("oauth-{label}-{short_id}");

    if let Err(err) = state
        .repo
        .create_expiring_token(
            user_id,
            &token_name,
            &hash_token(&access_token),
            &[SCOPE_MCP.to_string()],
            access_expires_at,
        )
        .await
    {
        tracing::error!(error = %err, "Failed to store OAuth access token");
        return oauth_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "Failed to issue access token",
        );
    }

    let refresh_token = generate_prefixed_secret("gt_ref_");
    let refresh_record = OAuthRefreshToken {
        token_hash: hash_token(&refresh_token),
        client_id: client.client_id.clone(),
        user_id,
        scope: SCOPE_MCP.to_string(),
        expires_at: now + Duration::days(REFRESH_TOKEN_TTL_DAYS),
        revoked_at: None,
        created_at: now,
    };

    if let Err(err) = state.repo.create_oauth_refresh_token(&refresh_record).await {
        tracing::error!(error = %err, "Failed to store OAuth refresh token");
        return oauth_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "Failed to issue refresh token",
        );
    }

    tracing::info!(
        client_id = %client.client_id,
        client_name = %client.client_name,
        "Issued OAuth MCP access and refresh tokens"
    );

    // Opportunistically prune expired OAuth rows at most once per PRUNE_INTERVAL_SECONDS
    let now_unix = now.timestamp();
    let prev = state.last_prune_unix.load(Ordering::Relaxed);
    if now_unix - prev >= PRUNE_INTERVAL_SECONDS
        && state
            .last_prune_unix
            .compare_exchange(prev, now_unix, Ordering::SeqCst, Ordering::Relaxed)
            .is_ok()
    {
        let repo = state.repo.clone();
        tokio::spawn(async move {
            if let Ok(pruned) = repo.prune_expired_oauth_records().await
                && pruned > 0
            {
                tracing::info!(pruned, "Pruned expired OAuth records");
            }
        });
    }

    let mut resp = (
        StatusCode::OK,
        Json(TokenResponseBody {
            access_token,
            token_type: "Bearer",
            expires_in: ACCESS_TOKEN_TTL_SECONDS,
            refresh_token,
            scope: SCOPE_MCP,
        }),
    )
        .into_response();
    let headers = resp.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
    with_cors(resp)
}

#[derive(Serialize)]
struct OAuthErrorBody<'a> {
    error: &'a str,
    error_description: &'a str,
}

fn enforce_rate_limit(
    state: &OAuthState,
    headers: &HeaderMap,
    bucket: &str,
    limit: (u32, StdDuration),
) -> Result<(), Response> {
    let ip = first_header_value(headers, "x-forwarded-for")
        .or_else(|| first_header_value(headers, "x-real-ip"))
        .unwrap_or_else(|| "unknown".to_string());
    let key = format!("{bucket}:{ip}");
    if let Err(retry_after) = state.rate_limiter.check(&key, limit.0, limit.1) {
        tracing::warn!(bucket, client_ip = %ip, retry_after, "OAuth rate limit exceeded");
        let mut resp = oauth_error(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_requests",
            "Too many OAuth requests. Please retry later.",
        );
        if let Ok(val) = HeaderValue::from_str(&retry_after.to_string()) {
            resp.headers_mut().insert(RETRY_AFTER, val);
        }
        return Err(resp);
    }
    Ok(())
}

fn oauth_error(status: StatusCode, error: &str, description: &str) -> Response {
    let mut resp = (
        status,
        Json(OAuthErrorBody {
            error,
            error_description: description,
        }),
    )
        .into_response();
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    with_cors(resp)
}

pub fn pkce_s256(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

fn generate_prefixed_secret(prefix: &str) -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    format!("{prefix}{}", URL_SAFE_NO_PAD.encode(bytes))
}

fn is_valid_redirect_uri(uri: &str) -> bool {
    let trimmed = uri.trim();
    if trimmed.is_empty()
        || trimmed.len() > 2048
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    trimmed.starts_with("https://")
        || trimmed.starts_with("http://localhost:")
        || trimmed.starts_with("http://localhost/")
        || trimmed == "http://localhost"
        || trimmed.starts_with("http://127.0.0.1:")
        || trimmed.starts_with("http://127.0.0.1/")
        || trimmed == "http://127.0.0.1"
}

fn parse_basic_auth(headers: &HeaderMap) -> Option<(String, String)> {
    let header = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let encoded = header
        .strip_prefix("Basic ")
        .or_else(|| header.strip_prefix("basic "))?
        .trim();
    let decoded_bytes = BASE64_STD.decode(encoded).ok()?;
    let decoded = String::from_utf8(decoded_bytes).ok()?;
    let (id, secret) = decoded.split_once(':')?;
    Some((percent_decode(id), percent_decode(secret)))
}

fn redirect_with_query(base: &str, params: &[(&str, &str)]) -> Response {
    let sep = if base.contains('?') { '&' } else { '?' };
    let query: String = params
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let location = format!("{base}{sep}{query}");

    let mut resp = StatusCode::FOUND.into_response();
    if let Ok(val) = HeaderValue::from_str(&location) {
        resp.headers_mut().insert(LOCATION, val);
    }
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                out.push('%');
                out.push_str(&format!("{byte:02X}"));
            }
        }
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3])
                && let Ok(val) = u8::from_str_radix(hex_str, 16)
            {
                out.push(val);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn html_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(ch),
        }
    }
    out
}

// MARK: - Multi-user OIDC & Native iOS Sign-In

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthProvidersResponse {
    google_enabled: bool,
    apple_native_enabled: bool,
    apple_web_enabled: bool,
}

async fn auth_providers(State(state): State<OAuthState>) -> Response {
    let cfg = state.oidc.config();
    (
        StatusCode::OK,
        Json(AuthProvidersResponse {
            google_enabled: cfg.google_enabled(),
            apple_native_enabled: cfg.apple_native_enabled,
            apple_web_enabled: cfg.apple_web_enabled(),
        }),
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppleNativeAuthRequest {
    identity_token: String,
    display_name: Option<String>,
    device_name: Option<String>,
    nonce: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthSessionUserDTO {
    id: Uuid,
    display_name: String,
    email: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthSessionResponse {
    token: String,
    user: AuthSessionUserDTO,
}

async fn auth_apple_native(
    State(state): State<OAuthState>,
    headers: HeaderMap,
    Json(req): Json<AppleNativeAuthRequest>,
) -> Response {
    if let Err(resp) = enforce_rate_limit(&state, &headers, "auth_apple", AUTH_RATE_LIMIT) {
        return resp;
    }

    let claims = match state
        .oidc
        .verify_apple_id_token(req.identity_token.trim(), req.nonce.as_deref())
        .await
    {
        Ok(c) => c,
        Err(err) => return err.into_response(),
    };

    let display_name = req
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or(claims.name.clone());

    let user = match resolve_oidc_user(&state, "apple", &claims, display_name).await {
        Ok(u) => u,
        Err(err) => return err.into_response(),
    };

    mint_mobile_api_session(&state, &user, "apple", req.device_name.as_deref()).await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MobileAuthExchangeRequest {
    code: String,
    device_name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct MobileExchangePayload {
    user_id: Uuid,
    provider: String,
    device_name: Option<String>,
}

async fn auth_mobile_exchange(
    State(state): State<OAuthState>,
    headers: HeaderMap,
    Json(req): Json<MobileAuthExchangeRequest>,
) -> Response {
    if let Err(resp) = enforce_rate_limit(&state, &headers, "auth_exchange", AUTH_RATE_LIMIT) {
        return resp;
    }

    let trimmed = req.code.trim();
    if trimmed.is_empty() {
        return AppError::BadRequest("Missing auth exchange code".to_string()).into_response();
    }

    let consumed = match state
        .repo
        .consume_oidc_login_state(&hash_token(trimmed))
        .await
    {
        Ok(Some(s)) if s.flow == "ios_exchange" => s,
        Ok(_) => {
            return AppError::Unauthorized("Invalid or expired sign-in code".to_string())
                .into_response();
        }
        Err(err) => return err.into_response(),
    };

    let payload: MobileExchangePayload = match serde_json::from_value(consumed.payload_json) {
        Ok(p) => p,
        Err(_) => {
            return AppError::Internal(anyhow::anyhow!("Malformed sign-in exchange state"))
                .into_response();
        }
    };

    let user = match state.repo.get_user(payload.user_id).await {
        Ok(Some(u)) => u,
        Ok(None) => {
            return AppError::Unauthorized("User account not found".to_string()).into_response();
        }
        Err(err) => return err.into_response(),
    };

    let device = req
        .device_name
        .as_deref()
        .or(payload.device_name.as_deref());
    mint_mobile_api_session(&state, &user, &payload.provider, device).await
}

#[derive(Debug, Deserialize)]
struct MobileGoogleStartQuery {
    redirect_uri: Option<String>,
    device_name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct IosOidcPayload {
    redirect_uri: String,
    device_name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct McpOidcPayload {
    client_id: String,
    redirect_uri: String,
    code_challenge: String,
    state: Option<String>,
    scope: String,
    resource: Option<String>,
}

async fn mobile_google_start(
    State(state): State<OAuthState>,
    headers: HeaderMap,
    Query(query): Query<MobileGoogleStartQuery>,
) -> Response {
    if let Err(resp) = enforce_rate_limit(&state, &headers, "auth_mobile_google", AUTH_RATE_LIMIT) {
        return resp;
    }

    let Some(client_id) = state.oidc.config().google_client_id.clone() else {
        return AppError::BadRequest(
            "Sign in with Google is not configured on this server".to_string(),
        )
        .into_response();
    };
    if !state.oidc.config().google_enabled() {
        return AppError::BadRequest(
            "Sign in with Google is not configured on this server".to_string(),
        )
        .into_response();
    }

    let app_redirect = query
        .redirect_uri
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("plainsets://auth/callback");

    if !app_redirect.starts_with("plainsets://") || app_redirect.len() > 256 {
        return AppError::BadRequest("Invalid mobile redirect_uri".to_string()).into_response();
    }

    let raw_state = generate_prefixed_secret("gt_oidc_");
    let nonce = generate_prefixed_secret("gt_nonce_");
    let login_state = OidcLoginState {
        state_hash: hash_token(&raw_state),
        provider: "google".to_string(),
        nonce: nonce.clone(),
        flow: "ios_app".to_string(),
        payload_json: serde_json::to_value(IosOidcPayload {
            redirect_uri: app_redirect.to_string(),
            device_name: query.device_name,
        })
        .unwrap_or_default(),
        expires_at: oidc_state_expiry(OIDC_STATE_TTL_MINUTES),
        used_at: None,
        created_at: Utc::now(),
    };

    if let Err(err) = state.repo.create_oidc_login_state(&login_state).await {
        tracing::error!(error = %err, "Failed to persist mobile Google OIDC state");
        return AppError::Internal(anyhow::anyhow!("Failed to initiate sign-in")).into_response();
    }

    let callback_uri = format!(
        "{}/auth/oidc/google/callback",
        resolve_public_origin(&headers)
    );
    redirect_with_query(
        GOOGLE_AUTH_URL,
        &[
            ("client_id", client_id.as_str()),
            ("redirect_uri", callback_uri.as_str()),
            ("response_type", "code"),
            ("scope", "openid email profile"),
            ("state", raw_state.as_str()),
            ("nonce", nonce.as_str()),
            ("prompt", "select_account"),
        ],
    )
}

async fn start_mcp_oidc_redirect(
    state: &OAuthState,
    headers: &HeaderMap,
    validated: &ValidatedAuthorizeRequest,
    provider: &str,
) -> Response {
    let raw_state = generate_prefixed_secret("gt_oidc_");
    let nonce = generate_prefixed_secret("gt_nonce_");
    let payload = McpOidcPayload {
        client_id: validated.client.client_id.clone(),
        redirect_uri: validated.redirect_uri.clone(),
        code_challenge: validated.code_challenge.clone(),
        state: validated.state.clone(),
        scope: validated.scope.clone(),
        resource: validated.resource.clone(),
    };

    let origin = resolve_public_origin(headers);

    match provider {
        "google" => {
            let Some(client_id) = state.oidc.config().google_client_id.clone() else {
                return render_authorize_page(
                    StatusCode::BAD_REQUEST,
                    validated,
                    state.oidc.config(),
                    Some("Sign in with Google is not configured on this server."),
                );
            };
            if !state.oidc.config().google_enabled() {
                return render_authorize_page(
                    StatusCode::BAD_REQUEST,
                    validated,
                    state.oidc.config(),
                    Some("Sign in with Google is not configured on this server."),
                );
            }

            let login_state = OidcLoginState {
                state_hash: hash_token(&raw_state),
                provider: "google".to_string(),
                nonce: nonce.clone(),
                flow: "mcp_oauth".to_string(),
                payload_json: serde_json::to_value(payload).unwrap_or_default(),
                expires_at: oidc_state_expiry(OIDC_STATE_TTL_MINUTES),
                used_at: None,
                created_at: Utc::now(),
            };
            if let Err(err) = state.repo.create_oidc_login_state(&login_state).await {
                tracing::error!(error = %err, "Failed to persist Google OIDC state");
                return render_authorize_page(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    validated,
                    state.oidc.config(),
                    Some("Failed to start Google sign-in. Please try again."),
                );
            }

            let callback_uri = format!("{origin}/auth/oidc/google/callback");
            redirect_with_query(
                GOOGLE_AUTH_URL,
                &[
                    ("client_id", client_id.as_str()),
                    ("redirect_uri", callback_uri.as_str()),
                    ("response_type", "code"),
                    ("scope", "openid email profile"),
                    ("state", raw_state.as_str()),
                    ("nonce", nonce.as_str()),
                    ("prompt", "select_account"),
                ],
            )
        }
        "apple" => {
            let Some(client_id) = state.oidc.config().apple_web_client_id.clone() else {
                return render_authorize_page(
                    StatusCode::BAD_REQUEST,
                    validated,
                    state.oidc.config(),
                    Some("Sign in with Apple (Web) is not configured on this server."),
                );
            };

            let login_state = OidcLoginState {
                state_hash: hash_token(&raw_state),
                provider: "apple".to_string(),
                nonce: nonce.clone(),
                flow: "mcp_oauth".to_string(),
                payload_json: serde_json::to_value(payload).unwrap_or_default(),
                expires_at: oidc_state_expiry(OIDC_STATE_TTL_MINUTES),
                used_at: None,
                created_at: Utc::now(),
            };
            if let Err(err) = state.repo.create_oidc_login_state(&login_state).await {
                tracing::error!(error = %err, "Failed to persist Apple OIDC state");
                return render_authorize_page(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    validated,
                    state.oidc.config(),
                    Some("Failed to start Apple sign-in. Please try again."),
                );
            }

            let callback_uri = format!("{origin}/auth/oidc/apple/callback");
            redirect_with_query(
                APPLE_AUTH_URL,
                &[
                    ("client_id", client_id.as_str()),
                    ("redirect_uri", callback_uri.as_str()),
                    ("response_type", "id_token"),
                    ("response_mode", "form_post"),
                    ("scope", "name email"),
                    ("state", raw_state.as_str()),
                    ("nonce", nonce.as_str()),
                ],
            )
        }
        _ => render_authorize_page(
            StatusCode::BAD_REQUEST,
            validated,
            state.oidc.config(),
            Some("Unsupported sign-in provider."),
        ),
    }
}

#[derive(Debug, Deserialize)]
struct GoogleCallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

async fn oidc_google_callback(
    State(state): State<OAuthState>,
    headers: HeaderMap,
    Query(query): Query<GoogleCallbackQuery>,
) -> Response {
    if let Some(err) = query.error.as_deref() {
        return oauth_error(
            StatusCode::UNAUTHORIZED,
            "access_denied",
            &format!("Google sign-in cancelled or failed: {err}"),
        );
    }

    let (Some(code), Some(raw_state)) = (query.code.as_deref(), query.state.as_deref()) else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Missing code or state parameter",
        );
    };

    let login_state = match state
        .repo
        .consume_oidc_login_state(&hash_token(raw_state))
        .await
    {
        Ok(Some(s)) if s.provider == "google" => s,
        Ok(_) => {
            return oauth_error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "Sign-in session expired or already used. Please try again.",
            );
        }
        Err(err) => {
            tracing::error!(error = %err, "Failed to consume Google OIDC state");
            return oauth_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "Database error",
            );
        }
    };

    let callback_uri = format!(
        "{}/auth/oidc/google/callback",
        resolve_public_origin(&headers)
    );
    let id_token = match state.oidc.exchange_google_code(code, &callback_uri).await {
        Ok(tok) => tok,
        Err(err) => return err.into_response(),
    };

    let claims = match state
        .oidc
        .verify_google_id_token(&id_token, Some(&login_state.nonce))
        .await
    {
        Ok(c) => c,
        Err(err) => return err.into_response(),
    };

    complete_oidc_login(&state, login_state, "google", &claims, claims.name.clone()).await
}

#[derive(Debug, Deserialize)]
struct AppleCallbackForm {
    id_token: Option<String>,
    state: Option<String>,
    user: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AppleUserField {
    name: Option<AppleUserName>,
}

#[derive(Debug, Deserialize)]
struct AppleUserName {
    #[serde(rename = "firstName")]
    first_name: Option<String>,
    #[serde(rename = "lastName")]
    last_name: Option<String>,
}

async fn oidc_apple_callback(
    State(state): State<OAuthState>,
    Form(form): Form<AppleCallbackForm>,
) -> Response {
    if let Some(err) = form.error.as_deref() {
        return oauth_error(
            StatusCode::UNAUTHORIZED,
            "access_denied",
            &format!("Apple sign-in cancelled or failed: {err}"),
        );
    }

    let (Some(id_token), Some(raw_state)) = (form.id_token.as_deref(), form.state.as_deref())
    else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Missing id_token or state parameter",
        );
    };

    let login_state = match state
        .repo
        .consume_oidc_login_state(&hash_token(raw_state))
        .await
    {
        Ok(Some(s)) if s.provider == "apple" => s,
        Ok(_) => {
            return oauth_error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "Sign-in session expired or already used. Please try again.",
            );
        }
        Err(err) => {
            tracing::error!(error = %err, "Failed to consume Apple OIDC state");
            return oauth_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "Database error",
            );
        }
    };

    let claims = match state
        .oidc
        .verify_apple_id_token(id_token, Some(&login_state.nonce))
        .await
    {
        Ok(c) => c,
        Err(err) => return err.into_response(),
    };

    let apple_name = form
        .user
        .as_deref()
        .and_then(|raw| serde_json::from_str::<AppleUserField>(raw).ok())
        .and_then(|u| u.name)
        .map(|n| {
            [n.first_name, n.last_name]
                .into_iter()
                .flatten()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|s| !s.is_empty());

    complete_oidc_login(&state, login_state, "apple", &claims, apple_name).await
}

async fn resolve_oidc_user(
    state: &OAuthState,
    provider: &str,
    claims: &VerifiedOidcClaims,
    display_name: Option<String>,
) -> Result<User, AppError> {
    let cfg = state.oidc.config();
    state
        .repo
        .resolve_or_create_oidc_user(&OidcIdentityInput {
            provider: provider.to_string(),
            subject: claims.subject.clone(),
            email: claims.email.clone(),
            email_verified: claims.email_verified,
            display_name,
            owner_email: cfg.owner_email.clone(),
            owner_user_id: cfg.default_user_id,
        })
        .await
}

async fn complete_oidc_login(
    state: &OAuthState,
    login_state: OidcLoginState,
    provider: &str,
    claims: &VerifiedOidcClaims,
    display_name: Option<String>,
) -> Response {
    let user = match resolve_oidc_user(state, provider, claims, display_name).await {
        Ok(u) => u,
        Err(err) => return err.into_response(),
    };

    match login_state.flow.as_str() {
        "mcp_oauth" => {
            let payload: McpOidcPayload = match serde_json::from_value(login_state.payload_json) {
                Ok(p) => p,
                Err(_) => {
                    return oauth_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "server_error",
                        "Invalid OAuth authorize state payload",
                    );
                }
            };

            let client = match state.repo.get_oauth_client(&payload.client_id).await {
                Ok(Some(c)) => c,
                Ok(None) => {
                    return oauth_error(
                        StatusCode::BAD_REQUEST,
                        "unauthorized_client",
                        "OAuth client no longer exists",
                    );
                }
                Err(_) => {
                    return oauth_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "server_error",
                        "Database error",
                    );
                }
            };

            let validated = ValidatedAuthorizeRequest {
                client,
                redirect_uri: payload.redirect_uri,
                code_challenge: payload.code_challenge,
                state: payload.state,
                scope: payload.scope,
                resource: payload.resource,
            };

            issue_mcp_auth_code_redirect(state, &validated, user.id).await
        }
        "ios_app" => {
            let payload: IosOidcPayload = match serde_json::from_value(login_state.payload_json) {
                Ok(p) => p,
                Err(_) => {
                    return oauth_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "server_error",
                        "Invalid mobile sign-in payload",
                    );
                }
            };

            let exchange_code = generate_prefixed_secret("gt_exch_");
            let exchange_state = OidcLoginState {
                state_hash: hash_token(&exchange_code),
                provider: provider.to_string(),
                nonce: String::new(),
                flow: "ios_exchange".to_string(),
                payload_json: serde_json::to_value(MobileExchangePayload {
                    user_id: user.id,
                    provider: provider.to_string(),
                    device_name: payload.device_name,
                })
                .unwrap_or_default(),
                expires_at: oidc_state_expiry(MOBILE_EXCHANGE_TTL_MINUTES),
                used_at: None,
                created_at: Utc::now(),
            };

            if let Err(err) = state.repo.create_oidc_login_state(&exchange_state).await {
                tracing::error!(error = %err, "Failed to persist mobile exchange code");
                return oauth_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "server_error",
                    "Failed to finish mobile sign-in",
                );
            }

            redirect_with_query(&payload.redirect_uri, &[("code", exchange_code.as_str())])
        }
        _ => oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Unknown OIDC flow",
        ),
    }
}

async fn mint_mobile_api_session(
    state: &OAuthState,
    user: &User,
    provider: &str,
    device_name: Option<&str>,
) -> Response {
    let sanitized_device: String = device_name
        .unwrap_or("ios")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(24)
        .collect::<String>()
        .to_ascii_lowercase();
    let label = if sanitized_device.is_empty() {
        "ios".to_string()
    } else {
        sanitized_device
    };
    let short_id = &Uuid::new_v4().simple().to_string()[..8];
    let token_name = format!("{provider}-{label}-{short_id}");

    let raw_token = generate_token();
    if let Err(err) = state
        .repo
        .upsert_named_token(
            user.id,
            &token_name,
            &hash_token(&raw_token),
            &[SCOPE_API.to_string()],
        )
        .await
    {
        tracing::error!(error = %err, "Failed to mint API token for OIDC user");
        return AppError::Internal(anyhow::anyhow!("Failed to create session token"))
            .into_response();
    }

    tracing::info!(user_id = %user.id, provider, token_name = %token_name, "Minted mobile API token via OIDC");

    let mut resp = (
        StatusCode::OK,
        Json(AuthSessionResponse {
            token: raw_token,
            user: AuthSessionUserDTO {
                id: user.id,
                display_name: user.display_name.clone(),
                email: user.email.clone(),
            },
        }),
    )
        .into_response();
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_s256_matches_rfc7636_vector() {
        // RFC 7636 Appendix B test vector
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            pkce_s256(verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn redirect_uri_validation_allows_https_and_localhost_only() {
        assert!(is_valid_redirect_uri("https://gemini.google.com/callback"));
        assert!(is_valid_redirect_uri("http://localhost:3000/cb"));
        assert!(is_valid_redirect_uri("http://127.0.0.1:8765/cb"));
        assert!(!is_valid_redirect_uri("http://evil.example.com/cb"));
        assert!(!is_valid_redirect_uri("javascript:alert(1)"));
    }
}
