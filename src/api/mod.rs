pub mod auth;
pub mod dto;
pub mod handlers;

use std::sync::Arc;

use axum::http::StatusCode;
use axum::middleware::from_fn_with_state;
use axum::routing::{get, post, put};
use axum::Router;
use tower_http::cors::{Any, CorsLayer};
use tower_http::trace::TraceLayer;

use crate::AppState;

/// Build the full HTTP router (UI + API).
pub fn router(state: Arc<AppState>) -> Router {
    let api = Router::new()
        .route("/health", get(handlers::system::health))
        .route("/auth/session", get(handlers::auth::session))
        .route("/auth/login", post(handlers::auth::login))
        .route("/auth/logout", post(handlers::auth::logout))
        .route("/config", get(handlers::system::config))
        .route("/settings", get(handlers::settings::get_settings))
        .route(
            "/settings/keystone",
            put(handlers::settings::update_keystone).delete(handlers::settings::clear_keystone),
        )
        .route(
            "/settings/keystone/test",
            post(handlers::settings::test_keystone),
        )
        .route(
            "/keystone-targets",
            get(handlers::keystone_targets::list_targets)
                .post(handlers::keystone_targets::create_target),
        )
        .route(
            "/keystone-targets/test",
            post(handlers::keystone_targets::test_unsaved),
        )
        .route(
            "/keystone-targets/:id",
            put(handlers::keystone_targets::update_target)
                .delete(handlers::keystone_targets::delete_target),
        )
        .route(
            "/keystone-targets/:id/test",
            post(handlers::keystone_targets::test_target),
        )
        .route(
            "/keystone-targets/:id/default",
            post(handlers::keystone_targets::make_default),
        )
        .route("/keystone/buckets", get(handlers::settings::list_buckets))
        .route("/stats", get(handlers::system::stats))
        .route(
            "/sources",
            get(handlers::sources::list_sources).post(handlers::sources::create_source),
        )
        .route(
            "/sources/:id",
            get(handlers::sources::get_source)
                .put(handlers::sources::update_source)
                .delete(handlers::sources::delete_source),
        )
        .route("/sources/:id/test", post(handlers::sources::test_source))
        .route(
            "/sources/:id/keystone/test",
            post(handlers::sources::test_source_keystone),
        )
        .route(
            "/sources/:id/backup",
            post(handlers::backups::create_backup),
        )
        .route(
            "/sources/:id/versions",
            get(handlers::versions::list_versions),
        )
        .route("/sources/:id/prune", post(handlers::versions::prune_source))
        .route("/backup-all", post(handlers::backups::backup_all))
        .route("/versions", get(handlers::versions::recent_versions))
        .route(
            "/versions/:id",
            get(handlers::versions::get_version).delete(handlers::versions::delete_version),
        )
        .route(
            "/versions/:id/artifacts/:artifact",
            get(handlers::versions::download_artifact),
        )
        .route(
            "/versions/:id/upload",
            post(handlers::versions::upload_version),
        )
        .layer(from_fn_with_state(state.clone(), auth::require_token));

    Router::new()
        .route("/", get(handlers::ui::index))
        .route("/sources", get(handlers::ui::sources))
        .route("/sources/new", get(handlers::ui::source))
        .route("/sources/:id/edit", get(handlers::ui::source))
        .route("/sources/:id/versions", get(handlers::ui::versions))
        .route("/settings", get(handlers::ui::settings))
        .route("/login", get(handlers::ui::login))
        .route("/static/app.css", get(handlers::ui::css))
        .route("/static/app.js", get(handlers::ui::js))
        .route("/static/icon.svg", get(handlers::ui::icon))
        .route("/favicon.ico", get(handlers::ui::icon))
        .nest("/api", api)
        .fallback(|| async { (StatusCode::NOT_FOUND, "Not Found") })
        .layer(TraceLayer::new_for_http())
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        )
        .with_state(state)
}
