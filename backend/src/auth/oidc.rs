use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration as StdDuration, Instant},
};

use chrono::{Duration, Utc};
use jsonwebtoken::{
    Algorithm, DecodingKey, Validation, decode, decode_header,
    jwk::{Jwk, JwkSet},
};
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use crate::{
    config::OidcConfig,
    error::{AppError, AppResult},
};

pub const APPLE_ISSUER: &str = "https://appleid.apple.com";
pub const APPLE_JWKS_URL: &str = "https://appleid.apple.com/auth/keys";
pub const GOOGLE_ISSUERS: &[&str] = &["https://accounts.google.com", "accounts.google.com"];
pub const GOOGLE_JWKS_URL: &str = "https://www.googleapis.com/oauth2/v3/certs";
pub const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const GOOGLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const APPLE_AUTH_URL: &str = "https://appleid.apple.com/auth/authorize";

const JWKS_TTL: StdDuration = StdDuration::from_secs(3600);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedOidcClaims {
    pub subject: String,
    pub email: Option<String>,
    pub email_verified: bool,
    pub name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawOidcClaims {
    sub: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default, deserialize_with = "deserialize_bool_or_string")]
    email_verified: bool,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    nonce: Option<String>,
}

fn deserialize_bool_or_string<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum BoolOrStr {
        Bool(bool),
        Str(String),
    }

    match Option::<BoolOrStr>::deserialize(deserializer)? {
        Some(BoolOrStr::Bool(b)) => Ok(b),
        Some(BoolOrStr::Str(s)) => Ok(s.eq_ignore_ascii_case("true")),
        None => Ok(false),
    }
}

#[derive(Clone)]
struct CachedJwks {
    jwks: JwkSet,
    fetched_at: Instant,
}

#[derive(Clone)]
pub struct OidcVerifier {
    config: OidcConfig,
    http: reqwest::Client,
    apple_jwks: Arc<RwLock<Option<CachedJwks>>>,
    google_jwks: Arc<RwLock<Option<CachedJwks>>>,
}

impl OidcVerifier {
    pub fn new(config: OidcConfig) -> Self {
        let http = reqwest::Client::builder()
            .timeout(StdDuration::from_secs(10))
            .build()
            .expect("build reqwest client");
        Self {
            config,
            http,
            apple_jwks: Arc::new(RwLock::new(None)),
            google_jwks: Arc::new(RwLock::new(None)),
        }
    }

    pub fn config(&self) -> &OidcConfig {
        &self.config
    }

    pub async fn verify_apple_id_token(
        &self,
        id_token: &str,
        expected_nonce: Option<&str>,
    ) -> AppResult<VerifiedOidcClaims> {
        let audiences = self.config.apple_accepted_audiences();
        if audiences.is_empty() {
            return Err(AppError::BadRequest(
                "Sign in with Apple is not configured on this server".to_string(),
            ));
        }

        self.verify_provider_token(
            id_token,
            APPLE_JWKS_URL,
            &self.apple_jwks,
            &[APPLE_ISSUER],
            &audiences,
            expected_nonce,
        )
        .await
    }

    pub async fn verify_google_id_token(
        &self,
        id_token: &str,
        expected_nonce: Option<&str>,
    ) -> AppResult<VerifiedOidcClaims> {
        let Some(client_id) = &self.config.google_client_id else {
            return Err(AppError::BadRequest(
                "Sign in with Google is not configured on this server".to_string(),
            ));
        };

        self.verify_provider_token(
            id_token,
            GOOGLE_JWKS_URL,
            &self.google_jwks,
            GOOGLE_ISSUERS,
            std::slice::from_ref(client_id),
            expected_nonce,
        )
        .await
    }

    pub async fn exchange_google_code(&self, code: &str, redirect_uri: &str) -> AppResult<String> {
        let (Some(client_id), Some(client_secret)) = (
            self.config.google_client_id.as_deref(),
            self.config.google_client_secret.as_deref(),
        ) else {
            return Err(AppError::BadRequest(
                "Google OIDC is not configured on this server".to_string(),
            ));
        };

        #[derive(Serialize)]
        struct TokenRequest<'a> {
            code: &'a str,
            client_id: &'a str,
            client_secret: &'a str,
            redirect_uri: &'a str,
            grant_type: &'static str,
        }

        #[derive(Deserialize)]
        struct TokenResponse {
            id_token: Option<String>,
        }

        let resp = self
            .http
            .post(GOOGLE_TOKEN_URL)
            .form(&TokenRequest {
                code,
                client_id,
                client_secret,
                redirect_uri,
                grant_type: "authorization_code",
            })
            .send()
            .await
            .map_err(|e| {
                AppError::Internal(anyhow::anyhow!("Google token exchange failed: {e}"))
            })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            tracing::warn!(%status, body = %body, "Google token endpoint rejected code");
            return Err(AppError::Unauthorized(
                "Google sign-in code exchange failed".to_string(),
            ));
        }

        let parsed: TokenResponse = resp.json().await.map_err(|e| {
            AppError::Internal(anyhow::anyhow!("Invalid Google token response: {e}"))
        })?;

        parsed.id_token.ok_or_else(|| {
            AppError::Unauthorized("Google token response did not include an id_token".to_string())
        })
    }

    async fn verify_provider_token(
        &self,
        id_token: &str,
        jwks_url: &str,
        cache: &RwLock<Option<CachedJwks>>,
        allowed_issuers: &[&str],
        allowed_audiences: &[String],
        expected_nonce: Option<&str>,
    ) -> AppResult<VerifiedOidcClaims> {
        let header = decode_header(id_token)
            .map_err(|_| AppError::Unauthorized("Malformed OIDC identity token".to_string()))?;
        let kid = header.kid.as_deref();

        // Try cached JWKS first; refresh once on unknown kid (handles key rotation seamlessly).
        let jwks = self.get_jwks(jwks_url, cache, false).await?;
        let has_kid = kid.is_none_or(|k| jwks.find(k).is_some());
        let jwks = if has_kid {
            jwks
        } else {
            self.get_jwks(jwks_url, cache, true).await?
        };

        verify_id_token_with_jwk_set(
            id_token,
            &jwks,
            allowed_issuers,
            allowed_audiences,
            expected_nonce,
        )
    }

    async fn get_jwks(
        &self,
        url: &str,
        cache: &RwLock<Option<CachedJwks>>,
        force_refresh: bool,
    ) -> AppResult<JwkSet> {
        if !force_refresh
            && let Some(cached) = cache.read().await.as_ref()
            && cached.fetched_at.elapsed() < JWKS_TTL
        {
            return Ok(cached.jwks.clone());
        }

        let resp = self.http.get(url).send().await.map_err(|e| {
            AppError::Internal(anyhow::anyhow!("Failed to fetch JWKS from {url}: {e}"))
        })?;
        if !resp.status().is_success() {
            return Err(AppError::Internal(anyhow::anyhow!(
                "JWKS endpoint {url} returned HTTP {}",
                resp.status()
            )));
        }

        let jwks: JwkSet = resp.json().await.map_err(|e| {
            AppError::Internal(anyhow::anyhow!("Invalid JWKS payload from {url}: {e}"))
        })?;

        let mut guard = cache.write().await;
        *guard = Some(CachedJwks {
            jwks: jwks.clone(),
            fetched_at: Instant::now(),
        });
        Ok(jwks)
    }
}

pub fn verify_id_token_with_jwk_set(
    id_token: &str,
    jwks: &JwkSet,
    allowed_issuers: &[&str],
    allowed_audiences: &[String],
    expected_nonce: Option<&str>,
) -> AppResult<VerifiedOidcClaims> {
    let header = decode_header(id_token)
        .map_err(|_| AppError::Unauthorized("Invalid OIDC identity token header".to_string()))?;

    let alg = match header.alg {
        Algorithm::RS256 | Algorithm::ES256 => header.alg,
        other => {
            return Err(AppError::Unauthorized(format!(
                "Unsupported OIDC JWT algorithm: {other:?}"
            )));
        }
    };

    let jwk: &Jwk = if let Some(kid) = header.kid.as_deref() {
        jwks.find(kid)
            .ok_or_else(|| AppError::Unauthorized("Unknown OIDC signing key".to_string()))?
    } else if jwks.keys.len() == 1 {
        &jwks.keys[0]
    } else {
        return Err(AppError::Unauthorized(
            "OIDC token missing key identifier (kid)".to_string(),
        ));
    };

    let decoding_key = DecodingKey::from_jwk(jwk)
        .map_err(|e| AppError::Unauthorized(format!("Invalid OIDC JWK: {e}")))?;

    let mut validation = Validation::new(alg);
    validation.leeway = 60;
    validation.validate_exp = true;
    validation.set_issuer(allowed_issuers);
    validation.aud = Some(allowed_audiences.iter().cloned().collect::<HashSet<_>>());

    let token_data = decode::<RawOidcClaims>(id_token, &decoding_key, &validation)
        .map_err(|e| AppError::Unauthorized(format!("OIDC identity token invalid: {e}")))?;

    let claims = token_data.claims;
    if claims.sub.trim().is_empty() {
        return Err(AppError::Unauthorized(
            "OIDC identity token missing subject".to_string(),
        ));
    }

    if let Some(expected) = expected_nonce {
        match claims.nonce.as_deref() {
            Some(actual) if actual == expected => {}
            _ => {
                return Err(AppError::Unauthorized(
                    "OIDC identity token nonce mismatch".to_string(),
                ));
            }
        }
    }

    Ok(VerifiedOidcClaims {
        subject: claims.sub,
        email: claims.email,
        email_verified: claims.email_verified,
        name: claims.name,
    })
}

/// Computes expiry timestamp for OIDC browser state / mobile exchange codes.
pub fn oidc_state_expiry(minutes: i64) -> chrono::DateTime<Utc> {
    Utc::now() + Duration::minutes(minutes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jsonwebtoken::{
        EncodingKey, Header, encode,
        jwk::{AlgorithmParameters, CommonParameters, RSAKeyParameters},
    };

    /// Test-only RSA-2048 JWK verification using a deterministic keypair generated via openssl isn't
    /// needed if we verify error paths and Apple's string/bool `email_verified` deserialization.
    #[test]
    fn deserializes_apple_string_and_bool_email_verified() {
        let s: RawOidcClaims = serde_json::from_str(
            r#"{"sub":"001.abc","email":"user@example.com","email_verified":"true"}"#,
        )
        .unwrap();
        assert!(s.email_verified);

        let b: RawOidcClaims = serde_json::from_str(
            r#"{"sub":"001.abc","email":"user@example.com","email_verified":true}"#,
        )
        .unwrap();
        assert!(b.email_verified);

        let f: RawOidcClaims = serde_json::from_str(r#"{"sub":"001.abc"}"#).unwrap();
        assert!(!f.email_verified);
    }

    #[test]
    fn rejects_hs256_algorithm_confusion() {
        #[derive(Serialize)]
        struct FakeClaims<'a> {
            sub: &'a str,
            iss: &'a str,
            aud: &'a str,
            exp: usize,
        }

        let token = encode(
            &Header::new(Algorithm::HS256),
            &FakeClaims {
                sub: "user-1",
                iss: APPLE_ISSUER,
                aud: "com.personal.BonsaiGymTracker",
                exp: (Utc::now() + Duration::minutes(5)).timestamp() as usize,
            },
            &EncodingKey::from_secret(b"secret"),
        )
        .unwrap();

        let jwks = JwkSet {
            keys: vec![Jwk {
                common: CommonParameters {
                    key_id: Some("k1".to_string()),
                    ..Default::default()
                },
                algorithm: AlgorithmParameters::RSA(RSAKeyParameters {
                    key_type: jsonwebtoken::jwk::RSAKeyType::RSA,
                    n: "AQAB".to_string(),
                    e: "AQAB".to_string(),
                }),
            }],
        };

        let err = verify_id_token_with_jwk_set(
            &token,
            &jwks,
            &[APPLE_ISSUER],
            &["com.personal.BonsaiGymTracker".to_string()],
            None,
        )
        .unwrap_err();
        assert!(matches!(err, AppError::Unauthorized(_)));
    }
}
