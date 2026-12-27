//! Levanta la API sobre la base de cada prueba.
#![allow(dead_code)]

pub mod correo;
pub mod keycloak;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use encorp_task_api::{app, config::Config, state::AppState};
use http_body_util::BodyExt;
use serde_json::Value;
use sqlx::MySqlPool;
use tower::ServiceExt;
use uuid::Uuid;

use keycloak::Keycloak;

pub struct Api {
    router: Router,
    pub state: AppState,
    pub db: MySqlPool,
    pub keycloak: Keycloak,
}

impl Api {
    pub async fn new(db: MySqlPool) -> Self {
        Self::with(db, &[]).await
    }

    /// Con variables de entorno propias de la prueba.
    pub async fn with(db: MySqlPool, env: &[(&str, &str)]) -> Self {
        let _ = tracing_subscriber::fmt()
            .with_env_filter("error")
            .with_test_writer()
            .try_init();
        let own = |name: &str| {
            let (_, value) = env.iter().find(|(key, _)| *key == name)?;
            Some((*value).to_owned())
        };
        let config = Config::from_lookup(&|name| match name {
            name if own(name).is_some() => own(name),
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
        let state = AppState::new(&config, db.clone(), keycloak.verifier()).unwrap();
        Self {
            router: app(&config, state.clone()),
            state,
            db,
            keycloak,
        }
    }

    /// Atiende en un puerto real, para lo que no cabe en una sola petición.
    pub async fn serve(&self) -> std::net::SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let router = self.router.clone();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        address
    }

    pub async fn get(&self, path: &str) -> (StatusCode, Value) {
        self.call("GET", path, None, None).await
    }

    pub async fn call(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        tenant: Option<Uuid>,
    ) -> (StatusCode, Value) {
        self.send(method, path, token, tenant, None).await
    }

    pub async fn send(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        tenant: Option<Uuid>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder().method(method).uri(path);
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(tenant) = tenant {
            request = request.header("x-tenant-id", tenant.to_string());
        }
        let body = match body {
            Some(json) => {
                request = request.header(header::CONTENT_TYPE, "application/json");
                Body::from(json.to_string())
            }
            None => Body::empty(),
        };
        let response = self
            .router
            .clone()
            .oneshot(request.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// Petición ya armada, para cuerpos que no son JSON. Devuelve también las cabeceras.
    pub async fn raw(&self, request: Request<Body>) -> (StatusCode, header::HeaderMap, Vec<u8>) {
        let response = self.router.clone().oneshot(request).await.unwrap();
        let (status, headers) = (response.status(), response.headers().clone());
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, headers, bytes.to_vec())
    }

    /// Como `send`, con la persona `subject` en la organización `tenant`.
    pub async fn act(
        &self,
        subject: &str,
        tenant: Uuid,
        method: &str,
        path: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let token = self.keycloak.token(subject);
        let body = (!body.is_null()).then_some(body);
        self.send(method, path, Some(&token), Some(tenant), body)
            .await
    }

    pub async fn tenant(&self, name: &str) -> Uuid {
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO tenants (id, name, subdomain) VALUES (?, ?, ?)")
            .bind(id.hyphenated())
            .bind(name)
            .bind(name)
            .execute(&self.db)
            .await
            .unwrap();
        id
    }

    /// Registra a la persona por la API y la une a la organización.
    pub async fn member(&self, subject: &str, tenant: Uuid, role: &str, active: bool) -> Uuid {
        let token = self.keycloak.token(subject);
        let (status, body) = self.call("PUT", "/v1/me", Some(&token), None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO memberships (id, staff_id, tenant_id, role, is_active) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(id.hyphenated())
        .bind(body["data"]["staff"]["id"].as_str().unwrap())
        .bind(tenant.hyphenated())
        .bind(role)
        .bind(active)
        .execute(&self.db)
        .await
        .unwrap();
        id
    }

    pub async fn project(&self, subject: &str, tenant: Uuid, key: &str) -> Uuid {
        let body = serde_json::json!({ "name": key, "key_code": key });
        self.created(subject, tenant, "/v1/projects", body).await
    }

    /// Crea algo por la API y devuelve su `id`.
    pub async fn created(&self, subject: &str, tenant: Uuid, path: &str, body: Value) -> Uuid {
        let (status, body) = self.act(subject, tenant, "POST", path, body).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["data"]["id"].as_str().unwrap().parse().unwrap()
    }
}
