use tokio::net::TcpListener;

use crate::config::Settings;
use crate::error::{AppError, AppResult};
use crate::{api, AppState};

use super::args::ServeArgs;

pub(super) async fn init() -> AppResult<()> {
    let settings = Settings::load()?;
    settings.ensure_dirs()?;
    let state = AppState::new(settings.clone()).await?;
    let recovered = state.recover_interrupted()?;
    println!("vuckup {} initialized", env!("CARGO_PKG_VERSION"));
    if recovered > 0 {
        println!("  recovered:     {recovered} interrupted version(s) marked failed");
    }
    println!("  data dir:      {}", settings.data_dir.display());
    println!("  metadata db:   {}", settings.database_path.display());
    println!("  backup root:   {}", settings.backup_root.display());
    println!("  secret store:  {}", state.secrets.active_backend());
    println!(
        "  access:        {}",
        match (
            settings.api_token.is_some(),
            settings.admin_password.is_some()
        ) {
            (true, true) => "bearer token + password login",
            (true, false) => "bearer token",
            (false, true) => "password login",
            (false, false) => "open (no authentication)",
        }
    );
    if !state.auth_required() {
        println!();
        println!(
            "Neither VUCKUP_API_TOKEN nor VUCKUP_ADMIN_PASSWORD is set. The API and UI will be \
             unauthenticated. The server listens on every interface by default, so set one of \
             them, or start it with --host 127.0.0.1 to keep it local."
        );
    }
    Ok(())
}

pub(super) async fn serve(args: ServeArgs) -> AppResult<()> {
    let mut settings = Settings::load()?;
    if let Some(host) = args.host {
        settings.server.host = host;
    }
    if let Some(port) = args.port {
        settings.server.port = port;
    }
    if settings.api_token.is_none()
        && settings.admin_password.is_none()
        && !settings.server.is_loopback()
    {
        tracing::warn!(
            "serving {} without authentication; set VUCKUP_API_TOKEN or \
             VUCKUP_ADMIN_PASSWORD, or pass --host 127.0.0.1 to keep it local",
            settings.server.address()
        );
    }
    let state = AppState::new(settings.clone()).await?;
    state.recover_interrupted()?;
    let address = settings.server.address();
    let listener = TcpListener::bind(&address)
        .await
        .map_err(|e| AppError::Internal(format!("failed to bind {address}: {e}")))?;
    tokio::spawn(crate::services::schedule::run(state.clone()));
    tracing::info!("vuckup listening on http://{address}");
    axum::serve(listener, api::router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(|e| AppError::Internal(format!("server error: {e}")))?;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("shutdown signal received");
}
