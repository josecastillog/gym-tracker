use std::sync::Arc;

use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};

use gym_tracker_api::{
    api::build_router_with_oidc,
    auth::{SCOPE_API, SCOPE_MCP, generate_token, hash_token},
    config::{Config, LogFormat},
    repo::{GymRepository, postgres::PostgresRepo},
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _ = dotenvy::dotenv();
    let config = Config::from_env()?;
    init_tracing(config.log_format);

    let args: Vec<String> = std::env::args().collect();
    if let Some(cmd) = args.get(1).map(String::as_str) {
        match cmd {
            "migrate" => {
                let repo = PostgresRepo::connect(&config.database_url, 2).await?;
                repo.run_migrations().await?;
                tracing::info!("Database migrations completed successfully");
                return Ok(());
            }
            "token" => {
                return handle_token_cli(&config, &args[2..]).await;
            }
            "serve" => {}
            other => {
                anyhow::bail!(
                    "Unknown command `{other}`. Usage: gym-tracker-api [serve | migrate | token create --name <name> [--scopes api,mcp]]"
                );
            }
        }
    }

    let pg_repo = PostgresRepo::connect(&config.database_url, config.db_max_connections).await?;

    if config.run_migrations_on_startup {
        tracing::info!("Running database migrations on startup");
        pg_repo.run_migrations().await?;
    }

    let repo: Arc<dyn GymRepository> = Arc::new(pg_repo);
    seed_bootstrap_tokens(&config, repo.as_ref()).await?;
    match repo.prune_expired_oauth_records().await {
        Ok(pruned) if pruned > 0 => {
            tracing::info!(pruned, "Pruned expired OAuth records on startup");
        }
        Ok(_) => {}
        Err(err) => {
            tracing::warn!(error = %err, "Failed to prune expired OAuth records on startup");
        }
    }

    let ct = CancellationToken::new();
    let router = build_router_with_oidc(
        repo,
        config.allowed_hosts.clone(),
        config.oidc.clone(),
        ct.clone(),
    );
    let addr = config.bind_addr()?;
    let listener = TcpListener::bind(addr).await?;
    tracing::info!(%addr, "PlainSets API + MCP server listening");

    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal(ct))
        .await?;

    tracing::info!("Server shut down cleanly");
    Ok(())
}

async fn seed_bootstrap_tokens(config: &Config, repo: &dyn GymRepository) -> anyhow::Result<()> {
    if let Some(raw_ios) = &config.bootstrap_ios_token {
        let hash = hash_token(raw_ios);
        repo.upsert_named_token(
            config.default_user_id,
            "bootstrap-ios",
            &hash,
            &[SCOPE_API.to_string()],
        )
        .await?;
        tracing::info!("Ensured bootstrap iOS API token is active");
    }

    if let Some(raw_mcp) = &config.bootstrap_mcp_token {
        let hash = hash_token(raw_mcp);
        repo.upsert_named_token(
            config.default_user_id,
            "bootstrap-mcp",
            &hash,
            &[SCOPE_MCP.to_string()],
        )
        .await?;
        tracing::info!("Ensured bootstrap MCP token is active");
    }

    Ok(())
}

async fn handle_token_cli(config: &Config, args: &[String]) -> anyhow::Result<()> {
    let Some("create") = args.first().map(String::as_str) else {
        anyhow::bail!("Usage: gym-tracker-api token create --name <name> [--scopes api,mcp]");
    };

    let mut name: Option<String> = None;
    let mut scopes = vec![SCOPE_API.to_string()];

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--name" => {
                i += 1;
                name = args.get(i).cloned();
            }
            "--scopes" => {
                i += 1;
                if let Some(raw) = args.get(i) {
                    scopes = raw
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                }
            }
            other => anyhow::bail!("Unknown flag `{other}`"),
        }
        i += 1;
    }

    let name = name.ok_or_else(|| anyhow::anyhow!("--name is required"))?;
    let pg_repo = PostgresRepo::connect(&config.database_url, 2).await?;
    let raw_token = generate_token();
    let token_hash = hash_token(&raw_token);
    let record = pg_repo
        .upsert_named_token(config.default_user_id, &name, &token_hash, &scopes)
        .await?;

    println!("Created token `{}` (id: {})", record.name, record.id);
    println!("Scopes: {}", record.scopes.join(", "));
    println!("Bearer token (save now, shown once):\n{raw_token}");
    Ok(())
}

fn init_tracing(format: LogFormat) {
    let env_filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("gym_tracker_api=info,tower_http=info"));

    match format {
        LogFormat::Json => {
            tracing_subscriber::registry()
                .with(env_filter)
                .with(fmt::layer().json())
                .init();
        }
        LogFormat::Pretty => {
            tracing_subscriber::registry()
                .with(env_filter)
                .with(fmt::layer().pretty())
                .init();
        }
    }
}

async fn shutdown_signal(ct: CancellationToken) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    tracing::info!("Received shutdown signal");
    ct.cancel();
}
