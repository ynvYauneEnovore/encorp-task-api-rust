mod client;
mod commit;
mod explain;
mod history;
mod repositories;
mod webhook;

use axum::extract::DefaultBodyLimit;
use utoipa_axum::{
    router::{OpenApiRouter, UtoipaMethodRouterExt},
    routes,
};

pub use client::GithubClient;

use crate::state::AppState;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(repositories::available))
        .routes(routes!(repositories::list, repositories::link))
        .routes(routes!(repositories::sync))
        .routes(routes!(repositories::update, repositories::unlink))
        .routes(routes!(history::list))
        .routes(routes!(history::of_task))
}

/// Fuera de `/v1`: es la dirección que ya está configurada en GitHub.
pub fn webhook_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(webhook::receive).layer(DefaultBodyLimit::max(webhook::MAX_BYTES)))
}
