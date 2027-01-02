pub mod api;
pub mod attestation;
pub mod config;
pub mod db;
pub mod migrations;

use std::sync::Arc;

use axum::Router;

pub use api::{build_app, AppState};
pub use config::{Config, Settings};

/// Create the app state and router for a given config + settings. Used by
/// `main` and by integration tests.
pub async fn app_with_config(config: Config, initial: Settings) -> (Router, AppState) {
    app_with_config_and_seed(config, initial, crate::migrations::SeedOffice::from_env()).await
}

/// Same as `app_with_config`, with an explicit seed office for the v1 -> v2
/// migration (useful for deterministic integration tests).
pub async fn app_with_config_and_seed(
    config: Config,
    initial: Settings,
    seed: crate::migrations::SeedOffice,
) -> (Router, AppState) {
    let db = db::open(
        &config.database_url,
        &initial,
        seed,
        &config.bootstrap_admin_code,
        &config.bootstrap_admin_password,
    )
    .await
    .expect("open database");
    let state = AppState {
        db,
        config: Arc::new(config),
    };
    let _ = api::photo_dir_ok(&state);
    let router = build_app(state.clone());
    (router, state)
}
