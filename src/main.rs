use std::net::{Ipv4Addr, SocketAddr};

use encorp_task_api::{
    app, auth::TokenVerifier, config::Config, db, state::AppState, templates, web,
};
use tokio::{net::TcpListener, signal};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,tower_http=info,sqlx=warn".into()),
        )
        .init();

    let config = Config::from_env()?;
    let pool = db::connect(&config.db).await?;
    db::MIGRATOR.run(&pool).await?;

    let state = AppState::new(&config, pool.clone(), TokenVerifier::new(&config.keycloak)?)?;
    templates::schedule(state.clone());
    web::rebuild::schedule(state.clone());
    let realtime = state.realtime.clone();
    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, config.port)).await?;
    tracing::info!(port = config.port, "WORKER API lista");
    let service = app(&config, state).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, service)
        .with_graceful_shutdown(async move {
            shutdown().await;
            realtime.close().await;
        })
        .await?;
    pool.close().await;
    Ok(())
}

async fn shutdown() {
    let terminate = async {
        match signal::unix::signal(signal::unix::SignalKind::terminate()) {
            Ok(mut stream) => {
                stream.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    tokio::select! {
        _ = signal::ctrl_c() => {}
        () = terminate => {}
    }
}
