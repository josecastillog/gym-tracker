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
    auth::{SCOPE_MCP, generate_token, hash_token},
    domain::models::{OAuthAuthorizationCode, OAuthClient, OAuthRefreshToken},
    repo::GymRepository,
};

const AUTH_CODE_TTL_MINUTES: i64 = 5;
const ACCESS_TOKEN_TTL_SECONDS: i64 = 86_400; // 24 hours
const REFRESH_TOKEN_TTL_DAYS: i64 = 90;
const PRUNE_INTERVAL_SECONDS: i64 = 600; // Opportunistically prune at most once per 10 minutes

const REGISTER_RATE_LIMIT: (u32, StdDuration) = (10, StdDuration::from_secs(900));
const AUTHORIZE_RATE_LIMIT: (u32, StdDuration) = (15, StdDuration::from_secs(300));
const TOKEN_RATE_LIMIT: (u32, StdDuration) = (30, StdDuration::from_secs(300));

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
    rate_limiter: Arc<RateLimiter>,
    last_prune_unix: Arc<AtomicI64>,
}

pub fn build_oauth_router(repo: Arc<dyn GymRepository>) -> Router {
    let state = OAuthState {
        repo,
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

    render_authorize_page(StatusCode::OK, &validated, None)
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

    let raw_key = form.access_key.as_deref().map(str::trim).unwrap_or("");
    if raw_key.is_empty() {
        return render_authorize_page(
            StatusCode::UNAUTHORIZED,
            &validated,
            Some("Please paste your MCP Bearer Token to approve this connection."),
        );
    }

    let key_hash = hash_token(raw_key);
    let token_record = match state.repo.verify_api_token(&key_hash).await {
        Ok(Some(rec)) if rec.scopes.iter().any(|s| s == SCOPE_MCP || s == "*") => rec,
        Ok(_) => {
            return render_authorize_page(
                StatusCode::UNAUTHORIZED,
                &validated,
                Some("Invalid MCP Bearer Token. Use your bootstrap-mcp-token (mcp scope)."),
            );
        }
        Err(err) => {
            tracing::error!(error = %err, "Failed to verify MCP access key during OAuth authorize");
            return render_authorize_page(
                StatusCode::INTERNAL_SERVER_ERROR,
                &validated,
                Some("Temporary server error while verifying token. Please try again."),
            );
        }
    };

    let raw_code = generate_prefixed_secret("gt_code_");
    let now = Utc::now();
    let auth_code = OAuthAuthorizationCode {
        code_hash: hash_token(&raw_code),
        client_id: validated.client.client_id.clone(),
        user_id: token_record.user_id,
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
            &validated,
            Some("Failed to issue authorization code. Please try again."),
        );
    }

    tracing::info!(
        client_id = %validated.client.client_id,
        client_name = %validated.client.client_name,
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

    let html = format!(
        r#"<!DOCTYPE html>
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
      padding: 20px;
      background: #121212;
      color: #f4f1ea;
      font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", "Segoe UI", Roboto, sans-serif;
    }}
    .card {{
      width: 100%;
      max-width: 420px;
      background: #1c1c1e;
      border: 1px solid #2c2c2e;
      border-radius: 18px;
      padding: 28px 24px;
      box-shadow: 0 20px 50px rgba(0, 0, 0, 0.45);
    }}
    .badge {{
      display: inline-block;
      font-size: 12px;
      font-weight: 600;
      letter-spacing: 0.04em;
      text-transform: uppercase;
      color: #e07a3d;
      background: rgba(224, 122, 61, 0.14);
      padding: 4px 10px;
      border-radius: 999px;
      margin-bottom: 12px;
    }}
    h1 {{ margin: 0 0 8px; font-size: 22px; line-height: 1.25; }}
    p {{ margin: 0 0 18px; font-size: 14px; line-height: 1.5; color: #a1a1aa; }}
    .scopes {{
      background: #141416;
      border: 1px solid #2c2c2e;
      border-radius: 12px;
      padding: 12px 14px;
      margin-bottom: 18px;
      font-size: 13px;
      color: #d4d4d8;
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
      background: #121214;
      color: #fff;
      font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
      font-size: 13px;
      margin-bottom: 16px;
    }}
    input[type="password"]:focus {{
      outline: none;
      border-color: #e07a3d;
    }}
    .error {{
      background: rgba(239, 68, 68, 0.14);
      border: 1px solid rgba(239, 68, 68, 0.4);
      color: #fca5a5;
      border-radius: 10px;
      padding: 10px 12px;
      font-size: 13px;
      margin-bottom: 16px;
    }}
    .actions {{ display: flex; flex-direction: row-reverse; gap: 10px; }}
    button {{
      flex: 1;
      padding: 12px 14px;
      border-radius: 12px;
      font-size: 14px;
      font-weight: 600;
      cursor: pointer;
      border: none;
    }}
    .approve {{ background: #e07a3d; color: #121212; }}
    .deny {{ background: #2c2c2e; color: #e4e4e7; }}
  </style>
</head>
<body>
  <main class="card">
    <span class="badge">PlainSets MCP · OAuth 2.1</span>
    <h1>Authorize {client_name}</h1>
    <p><strong>{client_name}</strong> is requesting MCP access to read/update your workout plans, inspect training history, and generate progression recommendations.</p>
    <div class="scopes">
      <strong>Scope:</strong> <code>mcp</code> (API admin/iOS endpoints remain isolated)
    </div>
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
      <label for="access_key">Your MCP Bearer Token (bootstrap-mcp-token)</label>
      <input id="access_key" name="access_key" type="password" placeholder="gt_live_..." autocomplete="current-password" autofocus />
      <div class="actions">
        <button class="approve" type="submit" name="action" value="approve">Approve &amp; Connect</button>
        <button class="deny" type="submit" name="action" value="deny">Deny</button>
      </div>
    </form>
  </main>
</body>
</html>"#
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
