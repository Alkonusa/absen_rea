use absen_server::{app_with_config, api, Config, Settings};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config = Config::from_env();
    let initial = Settings::from_env();
    let bind = config.bind.clone();
    let (app, state) = app_with_config(config, initial).await;
    let addr = api::socket_addr(&bind);
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("bind server address");
    tracing::info!("absen-server listening on http://{}", addr);
    if state.config.attestation_secret == "dev-secret-change-me" {
        tracing::warn!(
            "ATTESTATION_HMAC_SECRET is using the development default; set a real secret and replace the attestation adapter for production"
        );
    }
    axum::serve(listener, app).await.expect("server error");
}
