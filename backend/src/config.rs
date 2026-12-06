use std::net::SocketAddr;
use uuid::Uuid;

pub const DEFAULT_PERSONAL_USER_ID: Uuid = Uuid::from_u128(1);

#[derive(Debug, Clone)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub database_url: String,
    pub db_max_connections: u32,
    pub run_migrations_on_startup: bool,
    pub default_user_id: Uuid,
    pub bootstrap_ios_token: Option<String>,
    pub bootstrap_mcp_token: Option<String>,
    pub allowed_hosts: AllowedHostsConfig,
    pub log_format: LogFormat,
    pub oidc: OidcConfig,
}

#[derive(Debug, Clone)]
pub struct OidcConfig {
    pub default_user_id: Uuid,
    pub owner_email: Option<String>,
    pub google_client_id: Option<String>,
    pub google_client_secret: Option<String>,
    pub apple_client_ids: Vec<String>,
    pub apple_web_client_id: Option<String>,
    pub apple_native_enabled: bool,
}

impl Default for OidcConfig {
    fn default() -> Self {
        Self {
            default_user_id: DEFAULT_PERSONAL_USER_ID,
            owner_email: None,
            google_client_id: None,
            google_client_secret: None,
            apple_client_ids: vec!["com.personal.BonsaiGymTracker".to_string()],
            apple_web_client_id: None,
            apple_native_enabled: false,
        }
    }
}

impl OidcConfig {
    pub fn google_enabled(&self) -> bool {
        self.google_client_id.is_some() && self.google_client_secret.is_some()
    }

    pub fn apple_web_enabled(&self) -> bool {
        self.apple_web_client_id.is_some()
    }

    pub fn apple_accepted_audiences(&self) -> Vec<String> {
        let mut auds = self.apple_client_ids.clone();
        if let Some(web_id) = &self.apple_web_client_id
            && !auds.iter().any(|a| a == web_id)
        {
            auds.push(web_id.clone());
        }
        auds
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllowedHostsConfig {
    /// Default rmcp loopback allowlist (local dev)
    LoopbackOnly,
    /// Disable host check (e.g., behind Azure Container Apps managed ingress)
    Any,
    /// Explicit hostnames or host:port values
    Explicit(Vec<String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    Pretty,
    Json,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        let host = std::env::var("HOST").unwrap_or_else(|_| "0.0.0.0".to_string());
        let port = std::env::var("PORT")
            .ok()
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(8080);

        let database_url = std::env::var("DATABASE_URL")
            .map_err(|_| anyhow::anyhow!("DATABASE_URL must be set"))?;

        let db_max_connections = std::env::var("DB_MAX_CONNECTIONS")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(5);

        let run_migrations_on_startup = std::env::var("RUN_MIGRATIONS_ON_STARTUP")
            .ok()
            .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);

        let default_user_id = match std::env::var("DEFAULT_USER_ID") {
            Ok(raw) if !raw.trim().is_empty() => Uuid::parse_str(raw.trim())
                .map_err(|e| anyhow::anyhow!("Invalid DEFAULT_USER_ID: {e}"))?,
            _ => DEFAULT_PERSONAL_USER_ID,
        };

        let bootstrap_ios_token = non_empty_env("BOOTSTRAP_IOS_TOKEN");
        let bootstrap_mcp_token = non_empty_env("BOOTSTRAP_MCP_TOKEN");

        let allowed_hosts = match std::env::var("ALLOWED_HOSTS") {
            Ok(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    AllowedHostsConfig::LoopbackOnly
                } else if trimmed == "*" {
                    AllowedHostsConfig::Any
                } else {
                    let hosts: Vec<String> = trimmed
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if hosts.is_empty() {
                        AllowedHostsConfig::LoopbackOnly
                    } else {
                        AllowedHostsConfig::Explicit(hosts)
                    }
                }
            }
            Err(_) => AllowedHostsConfig::LoopbackOnly,
        };

        let log_format = match std::env::var("LOG_FORMAT")
            .unwrap_or_else(|_| "json".to_string())
            .to_ascii_lowercase()
            .as_str()
        {
            "pretty" => LogFormat::Pretty,
            _ => LogFormat::Json,
        };

        let owner_email = non_empty_env("OWNER_EMAIL");
        let google_client_id = non_empty_env("GOOGLE_CLIENT_ID");
        let google_client_secret = non_empty_env("GOOGLE_CLIENT_SECRET");
        let apple_web_client_id = non_empty_env("APPLE_WEB_CLIENT_ID");
        let apple_client_ids = match non_empty_env("APPLE_CLIENT_IDS") {
            Some(raw) => raw
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            None => vec!["com.personal.BonsaiGymTracker".to_string()],
        };
        let apple_native_enabled = std::env::var("APPLE_NATIVE_SIGN_IN_ENABLED")
            .ok()
            .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);

        let oidc = OidcConfig {
            default_user_id,
            owner_email,
            google_client_id,
            google_client_secret,
            apple_client_ids,
            apple_web_client_id,
            apple_native_enabled,
        };

        Ok(Self {
            host,
            port,
            database_url,
            db_max_connections,
            run_migrations_on_startup,
            default_user_id,
            bootstrap_ios_token,
            bootstrap_mcp_token,
            allowed_hosts,
            log_format,
            oidc,
        })
    }

    pub fn bind_addr(&self) -> anyhow::Result<SocketAddr> {
        let addr = format!("{}:{}", self.host, self.port).parse::<SocketAddr>()?;
        Ok(addr)
    }
}

fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}
