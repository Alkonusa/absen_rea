pub mod api;
pub mod attestation;
pub mod config;
pub mod db;

use std::sync::Arc;

use axum::Router;

pub use api::{build_app, AppState};
pub use config::{Config, Settings};

/// Create the app state and router for a given config + settings. Used by
/// `main` and by integration tests.
pub fn app_with_config(config: Config, initial: Settings) -> (Router, AppState) {
    let db = db::open(
        &config.database_path,
        &initial,
        &config.bootstrap_admin_code,
        &config.bootstrap_admin_password,
    )
    .expect("open database");
    let state = AppState {
        db,
        config: Arc::new(config),
    };
    let _ = api::photo_dir_ok(&state);
    let router = build_app(state.clone());
    (router, state)
}
