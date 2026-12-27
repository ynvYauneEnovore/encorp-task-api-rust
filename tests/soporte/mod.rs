//! Levanta la API sobre la base de cada prueba.
#![allow(dead_code)]

pub mod keycloak;

use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use encorp_task_api::{app, config::Config, state::AppState};
use http_body_util::BodyExt;
use serde_json::Value;
use sqlx::MySqlPool;
use tower::ServiceExt;

use keycloak::Keycloak;

pub struct Api {
    router: Router,
    pub db: MySqlPool,
    pub keycloak: Keycloak,
}

impl Api {
    pub async fn new(db: MySqlPool) -> Self {
        let _ = tracing_subscriber::fmt()
            .with_env_filter("error")
            .with_test_writer()
            .try_init();
        let config = Config::from_lookup(&|name| match name {
            "CORS_ORIGINS" => None,
            name if name.starts_with("DB_")
                && name != "DB_PORT"
                && name != "DB_MAX_CONNECTIONS" =>
            {
                Some("sin-uso".into())
            }
            name if name.starts_with("KEYCLOAK_") => Some("sin-uso".into()),
            _ => None,
        })
        .unwrap_or_else(|error| panic!("{error}"));
        let keycloak = Keycloak::start().await;
        let state = AppState {
            db: db.clone(),
            verifier: Arc::new(keycloak.verifier()),
        };
        Self {
            router: app(&config, state),
            db,
            keycloak,
        }
    }

    pub async fn get(&self, path: &str) -> (StatusCode, Value) {
        let request = Request::get(path).body(Body::empty()).unwrap();
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
}
