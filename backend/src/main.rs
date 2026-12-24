use chrono::{DateTime, Utc};
use clap::Parser;
use ghostpost_backend::auth::{
    reseal, AuthConfig, AuthService, SdkWorkosProvider, WorkosIdentityProvider,
};
use ghostpost_backend::blob::{s3::S3BlobStore, BlobStore};
use ghostpost_backend::cli::{AuthCommand, Cli, Command, DeletionCommand, ServeRole};
use ghostpost_backend::config::Config;
use ghostpost_backend::db::{migrate, pool};
use ghostpost_backend::error::AppError;
use ghostpost_backend::jobs::runner;
use ghostpost_backend::shutdown::{self, Shutdown};
use ghostpost_backend::telemetry::{self, ErrorCategory};
use sqlx::postgres::PgPoolOptions;
use std::sync::Arc;
use tracing::{error, info};

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("ghostpost-backend fatal: {err:#}");
        std::process::exit(1);
    }
}

async fn run() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Migrate { dry_run } => {
            telemetry::init_from_env()?;
            let config = Config::load_for_migrate()?;
            info!(dry_run, "running migrations");
            migrate::run(&config, dry_run).await?;
            Ok(())
        }
        Command::Serve { role, bind } => {
            telemetry::init_from_env()?;
            let _sentry = telemetry::init_sentry_from_env();
            let result = async {
                let mut config = Config::load_for_serve()?;
                if let Some(bind) = bind {
                    config.bind_addr = bind;
                }
                run_serve(config, role).await
            }
            .await;
            if let Err(err) = &result {
                report_serve_error(err);
            }
            result
        }
        Command::Deletion { command } => {
            telemetry::init_from_env()?;
            match command {
                DeletionCommand::Replay { restore_point } => {
                    if std::env::var("RESTORE_REPLAY_PENDING").as_deref() != Ok("true") {
                        return Err(AppError::Config(
                            "RESTORE_REPLAY_PENDING=true is required".into(),
                        )
                        .into());
                    }
                    let restore_point = restore_point
                        .or_else(|| std::env::var("RESTORE_POINT").ok())
                        .ok_or_else(|| {
                            AppError::Config("--restore-point or RESTORE_POINT is required".into())
                        })?
                        .parse::<DateTime<Utc>>()
                        .map_err(|_| AppError::Config("restore point must be RFC3339".into()))?;
                    let database_url = std::env::var("RESTORE_DATABASE_URL")
                        .map_err(|_| AppError::Config("RESTORE_DATABASE_URL is required".into()))?;
                    let guard_token = std::env::var("RESTORE_GUARD_TOKEN")
                        .map_err(|_| AppError::Config("RESTORE_GUARD_TOKEN is required".into()))?;
                    let pool = PgPoolOptions::new()
                        .max_connections(2)
                        .connect(&database_url)
                        .await?;
                    let blob = build_blob_store().await?;
                    let api_key = std::env::var("WORKOS_API_KEY")
                        .map_err(|_| AppError::Config("WORKOS_API_KEY is required".into()))?;
                    let provider: Arc<dyn WorkosIdentityProvider> = Arc::new(
                        SdkWorkosProvider::for_deletion(&api_key)
                            .map_err(|error| AppError::Config(error.to_string()))?,
                    );
                    let replayed = match ghostpost_backend::deletion::replay(
                        &pool,
                        blob,
                        provider,
                        restore_point,
                        &guard_token,
                    )
                    .await
                    {
                        Ok(count) => count,
                        Err(err) => {
                            error!(event = "deletion_replay_failed", error = %err, "deletion replay failed");
                            return Err(err.into());
                        }
                    };
                    info!(
                        event = "deletion_replay_complete",
                        replayed, "deletion replay complete"
                    );
                    pool.close().await;
                    Ok(())
                }
            }
        }
        Command::Auth { command } => {
            telemetry::init_from_env()?;
            let config = Config::load_for_serve()?;
            let auth = AuthConfig::load_from_env(config.is_development)?;
            let pool = pool::connect_app(&config).await?;
            match command {
                AuthCommand::ResealWorkosSessions => {
                    let n = reseal::reseal_workos_sessions(&pool, &auth).await?;
                    info!(resealed = n, "auth reseal-workos-sessions complete");
                    pool.close().await;
                    Ok(())
                }
            }
        }
    }
}

fn report_serve_error(err: &anyhow::Error) {
    let category = match err.downcast_ref::<AppError>() {
        Some(AppError::Config(_)) => ErrorCategory::ServeConfigError,
        Some(AppError::Database(_)) => ErrorCategory::ServeDatabaseError,
        Some(AppError::Migration(_)) => ErrorCategory::ServeMigrationError,
        Some(AppError::Worker(_)) => ErrorCategory::ServeWorkerError,
        // API/worker task exits and drain failures are captured where they occur.
        Some(AppError::Shutdown(_)) => return,
        _ => ErrorCategory::ServeFatal,
    };
    telemetry::capture_error(category);
}

fn build_auth_service(pool: sqlx::PgPool, config: &Config) -> anyhow::Result<Arc<AuthService>> {
    let auth_config = AuthConfig::load_from_env(config.is_development)?;
    let provider: Arc<dyn WorkosIdentityProvider> = Arc::new(
        SdkWorkosProvider::new(
            &auth_config.workos_api_key,
            &auth_config.workos_client_id,
            &auth_config.workos_webhook_secret,
        )
        .map_err(|err| AppError::Config(err.to_string()))?,
    );
    Ok(Arc::new(AuthService::new(pool, auth_config, provider)))
}

async fn build_blob_store() -> anyhow::Result<Arc<dyn BlobStore>> {
    Ok(Arc::new(
        S3BlobStore::from_env()
            .await
            .map_err(|err| AppError::Config(err.to_string()))?,
    ))
}

async fn run_serve(config: Config, role: ServeRole) -> anyhow::Result<()> {
    let shutdown = Shutdown::new(config.shutdown_deadline_secs);
    let pool = pool::connect_app(&config).await?;
    let auth = build_auth_service(pool.clone(), &config)?;

    let mut api_handle = if matches!(role, ServeRole::Api | ServeRole::All) {
        let app_state = ghostpost_backend::api::router::AppState {
            pool: pool.clone(),
            restore_replay_pending: config.restore_replay_pending,
            auth: auth.clone(),
        };
        let blob_store = build_blob_store().await?;
        let router = ghostpost_backend::api::router::build_with_blob_store(app_state, blob_store);
        let listener = tokio::net::TcpListener::bind(&config.bind_addr).await?;
        info!(addr = %config.bind_addr, ?role, "listening");
        let token = shutdown.token();
        Some(tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(async move {
                    token.cancelled().await;
                })
                .await
        }))
    } else {
        info!(?role, "worker-only; no HTTP bind");
        None
    };

    let mut worker_handle = if matches!(role, ServeRole::Worker | ServeRole::All) {
        let worker_config = config.clone();
        let worker_pool = pool.clone();
        let worker_auth = auth.clone();
        let worker_blob = build_blob_store().await?;
        let token = shutdown.token();
        Some(tokio::spawn(async move {
            runner::run(worker_pool, worker_config, worker_auth, worker_blob, token).await
        }))
    } else {
        None
    };

    let api_abort = api_handle.as_ref().map(|h| h.abort_handle());
    let worker_abort = worker_handle.as_ref().map(|h| h.abort_handle());

    let mut unexpected: Option<&'static str> = None;
    tokio::select! {
        _ = shutdown.wait_for_signal() => {
            info!("shutdown signal received; draining");
        }
        res = join_optional(&mut api_handle) => {
            unexpected = Some("api");
            if !matches!(&res, Err(err) if err.is_panic()) {
                telemetry::capture_error(ErrorCategory::ServeApiTaskExited);
            }
            error!(?res, "api task exited unexpectedly; initiating shutdown");
            shutdown.cancel();
            shutdown::log_join_result("api", res);
        }
        res = join_optional(&mut worker_handle) => {
            unexpected = Some("worker");
            if !matches!(&res, Err(err) if err.is_panic()) {
                telemetry::capture_error(ErrorCategory::ServeWorkerTaskExited);
            }
            error!(?res, "worker task exited unexpectedly; initiating shutdown");
            shutdown.cancel();
            shutdown::log_join_result("worker", res);
        }
    }

    let drain = async {
        if let Some(handle) = api_handle.take() {
            shutdown::log_join_result("api", handle.await);
        }
        if let Some(handle) = worker_handle.take() {
            shutdown::log_join_result("worker", handle.await);
        }
    };

    let drain_result = shutdown
        .drain_with_deadline(drain, || {
            if let Some(a) = api_abort {
                a.abort();
            }
            if let Some(a) = worker_abort {
                a.abort();
            }
        })
        .await;

    pool.close().await;

    match drain_result {
        Ok(()) => {
            if let Some(name) = unexpected {
                return Err(AppError::Shutdown(format!("{name} task exited unexpectedly")).into());
            }
            info!("shutdown complete");
            Ok(())
        }
        Err(err) => {
            error!(error = %err, "shutdown drain failed");
            telemetry::capture_error(ErrorCategory::ServeShutdownDrainFailed);
            Err(err.into())
        }
    }
}

async fn join_optional<T>(
    slot: &mut Option<tokio::task::JoinHandle<T>>,
) -> Result<T, tokio::task::JoinError> {
    match slot.take() {
        Some(handle) => handle.await,
        None => {
            std::future::pending::<()>().await;
            unreachable!()
        }
    }
}
