pub mod access;
pub mod activity;
pub mod ai;
pub mod audit;
pub mod auth;
pub mod avatars;
pub mod config;
pub mod db;
pub mod error;
pub mod github;
pub mod health;
pub mod http;
pub mod id;
pub mod images;
pub mod import;
pub mod mail;
pub mod me;
pub mod members;
pub mod milestones;
pub mod notifications;
pub mod preferences;
pub mod projects;
pub mod push;
pub mod realtime;
pub mod reports;
pub mod staff;
pub mod state;
pub mod tasks;
pub mod templates;
pub mod tenants;
pub mod text_enum;
pub mod web;
pub mod work_sessions;

use axum::{
    Json, Router,
    http::{HeaderName, HeaderValue, Method, StatusCode, header},
    middleware,
    routing::get,
};
use tower_http::{
    catch_panic::CatchPanicLayer,
    cors::CorsLayer,
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    timeout::TimeoutLayer,
    trace::TraceLayer,
};
use utoipa::{
    Modify, OpenApi,
    openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme},
};
use utoipa_axum::router::OpenApiRouter;
use utoipa_scalar::{Scalar, Servable};

use crate::{config::Config, state::AppState};

#[derive(OpenApi)]
#[openapi(
    // Solo aparecen en parámetros, y utoipa no los registra por su cuenta.
    components(schemas(notifications::Channel, reports::Format, web::taxonomy::Taxonomy)),
    info(title = "WORKER API", description = "Tareas, proyectos y contenido web de WORKER."),
    modifiers(&KeycloakSecurity)
)]
struct ApiDoc;

struct KeycloakSecurity;

impl Modify for KeycloakSecurity {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        openapi
            .components
            .get_or_insert_default()
            .add_security_scheme(
                "keycloak",
                SecurityScheme::Http(
                    HttpBuilder::new()
                        .scheme(HttpAuthScheme::Bearer)
                        .bearer_format("JWT")
                        .build(),
                ),
            );
    }
}

pub fn app(config: &Config, state: AppState) -> Router {
    // La autenticación corre primero y la auditoría después, ya con la persona conocida.
    let v1 = OpenApiRouter::new()
        .merge(me::router())
        .merge(preferences::router())
        .merge(notifications::router())
        .merge(avatars::router())
        .merge(tenants::router())
        .merge(members::router())
        .merge(projects::router())
        .merge(milestones::router())
        .merge(tasks::router())
        .merge(work_sessions::router())
        .merge(github::router())
        .merge(ai::router())
        .merge(activity::router())
        .merge(push::router())
        .merge(templates::router())
        .merge(reports::router())
        .merge(import::router())
        .merge(web::router())
        .merge(audit::router())
        .route_layer(middleware::from_fn_with_state(state.clone(), audit::record))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::authenticate,
        ))
        // Lo que se agrega después de las capas anteriores no pide token.
        .merge(avatars::public_router())
        .merge(web::public_router());
    let (router, mut api) = OpenApiRouter::with_openapi(ApiDoc::openapi())
        .nest("/v1", v1)
        .merge(github::webhook_router())
        .split_for_parts();
    name_operations(&mut api);

    let origins: Vec<HeaderValue> = config
        .cors_origins
        .iter()
        .filter_map(|origin| origin.parse().ok())
        .collect();
    let request_id = HeaderName::from_static("x-request-id");
    let cors = CorsLayer::new()
        .allow_origin(origins)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
        ])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            header::ACCEPT,
            HeaderName::from_static("x-tenant-id"),
        ])
        .expose_headers([request_id.clone()])
        .allow_credentials(true);

    let realtime = state.realtime.layer();
    let contract = Json(api.clone());
    router
        .merge(health::router())
        .with_state(state)
        .merge(Scalar::with_url("/reference", api))
        .route("/openapi.json", get(async || contract))
        .fallback(|| async {
            error::problem(
                StatusCode::NOT_FOUND,
                "route_not_found",
                "La ruta no existe.".into(),
            )
        })
        .layer(CatchPanicLayer::custom(
            |_: Box<dyn std::any::Any + Send>| {
                error::problem(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal_error",
                    "Error interno. Intenta de nuevo.".into(),
                )
            },
        ))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::GATEWAY_TIMEOUT,
            config.request_timeout,
        ))
        // Fuera del límite de tiempo: estas conexiones quedan abiertas.
        .layer(realtime)
        .layer(cors)
        .layer(PropagateRequestIdLayer::new(request_id.clone()))
        .layer(TraceLayer::new_for_http())
        .layer(SetRequestIdLayer::new(request_id, MakeRequestUuid))
}

/// Los módulos repiten nombres como `list`; el contrato exige que cada operación tenga el suyo.
fn name_operations(api: &mut utoipa::openapi::OpenApi) {
    for (path, item) in &mut api.paths.paths {
        let words: Vec<&str> = path
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|word| !word.is_empty())
            .collect();
        for (method, operation) in [
            ("get", &mut item.get),
            ("post", &mut item.post),
            ("put", &mut item.put),
            ("patch", &mut item.patch),
            ("delete", &mut item.delete),
        ] {
            if let Some(operation) = operation {
                operation.operation_id = Some(format!("{method}_{}", words.join("_")));
            }
        }
    }
}
