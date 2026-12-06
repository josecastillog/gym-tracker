pub mod oidc;

use std::sync::Arc;

use axum::{
    extract::{FromRequestParts, Request, State},
    http::{
        HeaderValue,
        header::{AUTHORIZATION, WWW_AUTHENTICATE},
        request::Parts,
    },
    middleware::Next,
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::RngCore;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{error::AppError, oauth::resolve_public_origin, repo::GymRepository};

pub const SCOPE_API: &str = "api";
pub const SCOPE_MCP: &str = "mcp";

#[derive(Debug, Clone)]
pub struct AuthContext {
    pub user_id: Uuid,
    pub token_id: Uuid,
    pub scopes: Vec<String>,
}

impl AuthContext {
    pub fn has_scope(&self, required: &str) -> bool {
        self.scopes.iter().any(|s| s == required || s == "*")
    }
}

impl<S> FromRequestParts<S> for AuthContext
where
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<AuthContext>()
            .cloned()
            .ok_or_else(|| AppError::Unauthorized("Missing authentication context".to_string()))
    }
}

/// Computes lowercase hex SHA-256 of a raw Bearer token.
pub fn hash_token(raw_token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw_token.as_bytes());
    hex::encode(hasher.finalize())
}

/// Generates a high-entropy Personal Access Token (`gt_live_<base64url>`).
pub fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    format!("gt_live_{}", URL_SAFE_NO_PAD.encode(bytes))
}

#[derive(Clone)]
pub struct AuthMiddlewareState {
    pub repo: Arc<dyn GymRepository>,
    pub required_scope: &'static str,
}

pub async fn require_bearer_auth(
    State(state): State<AuthMiddlewareState>,
    mut req: Request,
    next: Next,
) -> Result<Response, Response> {
    if state.required_scope == SCOPE_MCP && req.method() == axum::http::Method::OPTIONS {
        let mut resp = axum::http::StatusCode::NO_CONTENT.into_response();
        let headers = resp.headers_mut();
        headers.insert(
            axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static("*"),
        );
        headers.insert(
            axum::http::header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, POST, DELETE, OPTIONS"),
        );
        headers.insert(
            axum::http::header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static(
                "Authorization, Content-Type, Accept, MCP-Protocol-Version, Mcp-Session-Id",
            ),
        );
        return Ok(resp);
    }

    let origin = if state.required_scope == SCOPE_MCP {
        Some(resolve_public_origin(req.headers()))
    } else {
        None
    };

    let raw_header = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| {
            mcp_aware_auth_error(
                AppError::Unauthorized("Missing Authorization header".to_string()),
                origin.as_deref(),
                false,
            )
        })?;

    let token = raw_header
        .strip_prefix("Bearer ")
        .or_else(|| raw_header.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| {
            mcp_aware_auth_error(
                AppError::Unauthorized("Authorization header must be `Bearer <token>`".to_string()),
                origin.as_deref(),
                false,
            )
        })?;

    let token_hash = hash_token(token);
    let record = state
        .repo
        .verify_api_token(&token_hash)
        .await
        .map_err(IntoResponse::into_response)?
        .ok_or_else(|| {
            mcp_aware_auth_error(
                AppError::Unauthorized("Invalid or revoked bearer token".to_string()),
                origin.as_deref(),
                false,
            )
        })?;

    let ctx = AuthContext {
        user_id: record.user_id,
        token_id: record.id,
        scopes: record.scopes,
    };

    if !ctx.has_scope(state.required_scope) {
        return Err(mcp_aware_auth_error(
            AppError::Forbidden(format!(
                "Token does not include required `{}` scope",
                state.required_scope
            )),
            origin.as_deref(),
            true,
        ));
    }

    req.extensions_mut().insert(ctx);
    Ok(next.run(req).await)
}

fn mcp_aware_auth_error(
    err: AppError,
    mcp_origin: Option<&str>,
    insufficient_scope: bool,
) -> Response {
    let mut resp = err.into_response();
    if let Some(origin) = mcp_origin {
        let challenge = if insufficient_scope {
            format!(
                "Bearer error=\"insufficient_scope\", scope=\"{SCOPE_MCP}\", resource_metadata=\"{origin}/.well-known/oauth-protected-resource\""
            )
        } else {
            format!(
                "Bearer resource_metadata=\"{origin}/.well-known/oauth-protected-resource\", scope=\"{SCOPE_MCP}\""
            )
        };
        if let Ok(val) = HeaderValue::from_str(&challenge) {
            resp.headers_mut().insert(WWW_AUTHENTICATE, val);
        }
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_prefixed_unique_tokens_and_deterministic_hashes() {
        let t1 = generate_token();
        let t2 = generate_token();
        assert!(t1.starts_with("gt_live_"));
        assert_ne!(t1, t2);
        assert_eq!(hash_token(&t1), hash_token(&t1));
        assert_eq!(hash_token(&t1).len(), 64);
    }
}
