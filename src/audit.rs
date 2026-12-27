use axum::{
    Json,
    extract::{MatchedPath, Request, State},
    http::Method,
    middleware::Next,
    response::Response,
};
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::{Uuid, fmt::Hyphenated};

use crate::{
    access::{Permission, TenantContext, TenantSlot},
    auth::CurrentUser,
    error::{ApiResult, Problem},
    http::{Page, Paging, Query},
    state::AppState,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(list))
}

fn truncate(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

/// `/v1/tasks/{id}/comments` → `tasks.comments`
fn entity_of(route: &str) -> String {
    let words: Vec<&str> = route
        .split('/')
        .filter(|s| !s.is_empty() && !s.starts_with('{') && *s != "v1")
        .collect();
    match words.as_slice() {
        [] => "unknown".into(),
        [only] => truncate(only, 60),
        [first, .., last] => truncate(&format!("{first}.{last}"), 60),
    }
}

/// Registra toda escritura, incluidas las rechazadas por falta de permisos.
pub async fn record(State(state): State<AppState>, mut request: Request, next: Next) -> Response {
    if matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    ) {
        return next.run(request).await;
    }
    let method = request.method().to_string();
    let path = request.uri().path().to_owned();
    let entity = request
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| entity_of(&path), |route| entity_of(route.as_str()));
    let entity_id = path.rsplit('/').find_map(|s| Uuid::parse_str(s).ok());
    let actor = request.extensions().get::<CurrentUser>().cloned();
    let slot = TenantSlot::default();
    request.extensions_mut().insert(slot.clone());

    let response = next.run(request).await;

    let result = sqlx::query(
        "INSERT INTO audit_logs
           (id, tenant_id, actor_sub, actor_name, method, entity, entity_id, path, status_code)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().hyphenated())
    .bind(slot.0.get().map(|id| id.hyphenated()))
    .bind(actor.as_ref().map(|a| truncate(&a.subject, 64)))
    .bind(
        actor
            .as_ref()
            .and_then(|a| a.name.as_deref())
            .map(|n| truncate(n, 150)),
    )
    .bind(method)
    .bind(entity)
    .bind(entity_id.map(|id| id.to_string()))
    .bind(truncate(&path, 255))
    .bind(response.status().as_u16())
    .execute(&state.db)
    .await;
    if let Err(error) = result {
        tracing::warn!(%error, "no se pudo registrar la auditoría");
    }
    response
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct AuditEntry {
    #[sqlx(try_from = "Hyphenated")]
    pub id: Uuid,
    pub actor_name: Option<String>,
    pub method: String,
    pub entity: String,
    pub entity_id: Option<String>,
    pub path: String,
    pub status_code: i32,
    pub created_at: DateTime<Utc>,
}

/// Escrituras hechas en la organización activa
#[utoipa::path(get, path = "/audit", tag = "audit", security(("keycloak" = [])),
    params(Paging, ("X-Tenant-Id" = Option<Uuid>, Header, description = "Organización activa")),
    responses((status = 200, body = Page<AuditEntry>), (status = 403, body = Problem)))]
async fn list(
    State(state): State<AppState>,
    tenant: TenantContext,
    Query(paging): Query<Paging>,
) -> ApiResult<Json<Page<AuditEntry>>> {
    tenant.require(Permission::AuditRead)?;
    let tenant_id = tenant.tenant_id.hyphenated();
    let total = sqlx::query_scalar("SELECT COUNT(*) FROM audit_logs WHERE tenant_id = ?")
        .bind(tenant_id)
        .fetch_one(&state.db)
        .await?;
    let data = sqlx::query_as(
        "SELECT id, actor_name, method, entity, entity_id, path, status_code, created_at
         FROM audit_logs WHERE tenant_id = ?
         ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?",
    )
    .bind(tenant_id)
    .bind(paging.limit())
    .bind(paging.offset())
    .fetch_all(&state.db)
    .await?;
    Ok(Json(Page {
        data,
        meta: paging.meta(total),
    }))
}

#[cfg(test)]
mod tests {
    use super::entity_of;

    #[test]
    fn describes_routes() {
        assert_eq!(entity_of("/v1/me"), "me");
        assert_eq!(entity_of("/v1/tasks/{id}"), "tasks");
        assert_eq!(
            entity_of("/v1/tasks/{id}/comments/{comment}"),
            "tasks.comments"
        );
    }
}
