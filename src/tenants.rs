use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, MySqlPool};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    access::{Permission, TenantContext},
    auth::CurrentUser,
    error::{ApiResult, AppError, Problem},
    http::{Body, Data, Page, Paging, Path, Query, text},
    id::Id,
    staff,
    state::AppState,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(remove))
        .routes(routes!(current, update_current))
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct Tenant {
    pub id: Id,
    pub name: String,
    pub subdomain: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Deserialize, ToSchema)]
pub struct NewTenant {
    #[schema(example = "Mi empresa")]
    name: String,
    /// Letras minúsculas, números y guiones.
    #[schema(example = "mi-empresa")]
    subdomain: String,
}

#[derive(Deserialize, ToSchema)]
pub struct TenantPatch {
    name: Option<String>,
    subdomain: Option<String>,
}

fn subdomain(value: &str) -> ApiResult<String> {
    let value = text("subdomain", value, 63)?.to_lowercase();
    let valid = value
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !value.starts_with('-')
        && !value.ends_with('-');
    if valid {
        Ok(value)
    } else {
        Err(AppError::invalid(
            "El campo subdomain solo admite letras minúsculas, números y guiones.",
        ))
    }
}

fn taken(error: sqlx::Error) -> AppError {
    AppError::duplicate(error, "subdomain_taken", "Ese subdominio ya está en uso.")
}

async fn find(db: &MySqlPool, id: Id) -> ApiResult<Tenant> {
    sqlx::query_as(
        "SELECT id, name, subdomain, created_at FROM tenants WHERE id = ? AND deleted_at IS NULL",
    )
    .bind(id)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| AppError::NotFound("La organización no existe.".into()))
}

/// Todas las organizaciones (solo administración de la plataforma)
#[utoipa::path(get, path = "/tenants", tag = "organizaciones", security(("keycloak" = [])), params(Paging),
    responses((status = 200, body = Page<Tenant>), (status = 403, body = Problem)))]
async fn list(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(paging): Query<Paging>,
) -> ApiResult<Json<Page<Tenant>>> {
    user.require_platform_admin()?;
    let total = sqlx::query_scalar("SELECT COUNT(*) FROM tenants WHERE deleted_at IS NULL")
        .fetch_one(&state.db)
        .await?;
    let data = sqlx::query_as(
        "SELECT id, name, subdomain, created_at FROM tenants
         WHERE deleted_at IS NULL ORDER BY name, id LIMIT ? OFFSET ?",
    )
    .bind(paging.limit())
    .bind(paging.offset())
    .fetch_all(&state.db)
    .await?;
    Ok(Json(Page {
        data,
        meta: paging.meta(total),
    }))
}

/// Crea una organización; quien la crea queda como su primer administrador
#[utoipa::path(post, path = "/tenants", tag = "organizaciones", security(("keycloak" = [])), request_body = NewTenant,
    responses((status = 201, body = Data<Tenant>), (status = 403, body = Problem), (status = 409, body = Problem)))]
async fn create(
    State(state): State<AppState>,
    user: CurrentUser,
    Body(body): Body<NewTenant>,
) -> ApiResult<(StatusCode, Json<Data<Tenant>>)> {
    user.require_platform_admin()?;
    let creator = staff::find_by_subject(&state.db, &user.subject)
        .await?
        .ok_or_else(|| AppError::NotFound("Tu usuario todavía no está registrado.".into()))?;
    let id = Id::new();
    let mut tx = state.db.begin().await?;
    sqlx::query("INSERT INTO tenants (id, name, subdomain) VALUES (?, ?, ?)")
        .bind(id)
        .bind(text("name", &body.name, 150)?)
        .bind(subdomain(&body.subdomain)?)
        .execute(&mut *tx)
        .await
        .map_err(taken)?;
    sqlx::query(
        "INSERT INTO memberships (id, staff_id, tenant_id, role, is_active) VALUES (?, ?, ?, 'ADMIN', 1)",
    )
    .bind(Id::new())
    .bind(creator.id)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let data = find(&state.db, id).await?;
    Ok((StatusCode::CREATED, Json(Data { data })))
}

/// Elimina una organización (solo administración de la plataforma)
#[utoipa::path(delete, path = "/tenants/{id}", tag = "organizaciones", security(("keycloak" = [])), params(("id" = Uuid, Path)),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem)))]
async fn remove(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Id>,
) -> ApiResult<StatusCode> {
    user.require_platform_admin()?;
    find(&state.db, id).await?;
    sqlx::query("UPDATE tenants SET deleted_at = NOW() WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Organización activa
#[utoipa::path(get, path = "/tenant", tag = "organizaciones", security(("keycloak" = [])),
    params(("X-Tenant-Id" = Option<Uuid>, Header)), responses((status = 200, body = Data<Tenant>)))]
async fn current(
    State(state): State<AppState>,
    tenant: TenantContext,
) -> ApiResult<Json<Data<Tenant>>> {
    let data = find(&state.db, tenant.tenant_id).await?;
    Ok(Json(Data { data }))
}

/// Cambia el nombre o el subdominio de la organización activa
#[utoipa::path(patch, path = "/tenant", tag = "organizaciones", security(("keycloak" = [])),
    params(("X-Tenant-Id" = Option<Uuid>, Header)), request_body = TenantPatch,
    responses((status = 200, body = Data<Tenant>), (status = 403, body = Problem), (status = 409, body = Problem)))]
async fn update_current(
    State(state): State<AppState>,
    tenant: TenantContext,
    Body(body): Body<TenantPatch>,
) -> ApiResult<Json<Data<Tenant>>> {
    tenant.require(Permission::TenantUpdate)?;
    let name = body.name.map(|v| text("name", &v, 150)).transpose()?;
    let subdomain = body.subdomain.map(|v| subdomain(&v)).transpose()?;
    sqlx::query(
        "UPDATE tenants SET name = COALESCE(?, name), subdomain = COALESCE(?, subdomain) WHERE id = ?",
    )
    .bind(name)
    .bind(subdomain)
    .bind(tenant.tenant_id)
    .execute(&state.db)
    .await
    .map_err(taken)?;
    let data = find(&state.db, tenant.tenant_id).await?;
    Ok(Json(Data { data }))
}

#[cfg(test)]
mod tests {
    use super::subdomain;

    #[test]
    fn normalizes_and_checks_subdomains() {
        assert_eq!(
            subdomain(" Mi-Empresa ").ok().as_deref(),
            Some("mi-empresa")
        );
        for bad in ["con espacio", "-inicio", "fin-", "ñandu", ""] {
            assert!(subdomain(bad).is_err(), "{bad}");
        }
    }
}
