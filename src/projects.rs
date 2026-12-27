use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, FromRow, MySqlPool};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    access::{Permission, Role, TenantContext},
    error::{ApiResult, AppError, Problem},
    http::{Body, Data, Page, Paging, Path, Query, text},
    id::Id,
    state::AppState,
    text_enum,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(get, update, remove))
        .routes(routes!(members))
        .routes(routes!(assign, unassign))
}

text_enum! {
    pub enum ProjectStatus {
        Active => "ACTIVE",
        OnHold => "ON_HOLD",
        Completed => "COMPLETED",
    }
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct Project {
    pub id: Id,
    pub name: String,
    #[schema(example = "WEB")]
    pub key_code: String,
    #[sqlx(try_from = "String")]
    pub status: ProjectStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct ProjectMember {
    pub membership_id: Id,
    pub full_name: String,
    pub avatar_url: Option<String>,
    #[sqlx(try_from = "String")]
    pub role: Role,
    pub assigned_at: DateTime<Utc>,
}

#[derive(Deserialize, ToSchema)]
pub struct NewProject {
    name: String,
    /// Prefijo de las tareas, por ejemplo WEB en WEB-12.
    key_code: String,
}

#[derive(Deserialize, ToSchema)]
pub struct ProjectPatch {
    name: Option<String>,
    key_code: Option<String>,
    status: Option<ProjectStatus>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ProjectFilter {
    status: Option<ProjectStatus>,
}

/// Condición que limita `p` (projects) a lo que la persona puede ver.
/// Recibe tres valores: organización, si ve todo y su membresía.
pub const VISIBLE: &str = "p.tenant_id = ? AND p.deleted_at IS NULL
     AND (? OR p.id IN (SELECT a.project_id FROM project_assignments a WHERE a.membership_id = ?))";

const COLUMNS: &str = "p.id, p.name, p.key_code, p.status, p.created_at, p.updated_at";

/// Proyecto visible para la persona, o 404 sin revelar si existe.
pub async fn find(db: &MySqlPool, tenant: &TenantContext, id: Id) -> ApiResult<Project> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM projects p WHERE {VISIBLE} AND p.id = ?"
    )))
    .bind(tenant.tenant_id)
    .bind(tenant.sees_all_projects())
    .bind(tenant.membership_id)
    .bind(id)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| AppError::NotFound("El proyecto no existe.".into()))
}

/// Personas activas que pueden ver el proyecto.
pub async fn audience(db: &MySqlPool, project: Id) -> sqlx::Result<Vec<Id>> {
    sqlx::query_scalar(
        "SELECT DISTINCT m.staff_id FROM projects p JOIN memberships m ON m.tenant_id = p.tenant_id
         WHERE p.id = ? AND m.is_active = 1 AND (m.role IN ('ADMIN', 'MANAGER')
           OR EXISTS (SELECT 1 FROM project_assignments a WHERE a.membership_id = m.id AND a.project_id = p.id))",
    )
    .bind(project)
    .fetch_all(db)
    .await
}

/// Mismo formato que reconoce el webhook en los commits: `WEB`, `API-V2`.
fn key_code(value: &str) -> ApiResult<String> {
    let value = text("key_code", value, 20)?.to_uppercase();
    let valid = value.split('-').all(|part| {
        part.starts_with(|c: char| c.is_ascii_uppercase())
            && part
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    });
    if valid {
        Ok(value)
    } else {
        Err(AppError::invalid(
            "El campo key_code solo admite letras, números y guiones, y cada parte empieza con una letra.",
        ))
    }
}

fn taken(error: sqlx::Error) -> AppError {
    AppError::duplicate(error, "key_code_taken", "Otro proyecto ya usa esa clave.")
}

/// Proyectos visibles en la organización activa
#[utoipa::path(get, path = "/projects", tag = "proyectos", security(("keycloak" = [])),
    params(Paging, ProjectFilter, ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Page<Project>)))]
async fn list(
    State(state): State<AppState>,
    tenant: TenantContext,
    Query(paging): Query<Paging>,
    Query(filter): Query<ProjectFilter>,
) -> ApiResult<Json<Page<Project>>> {
    tenant.require(Permission::ProjectRead)?;
    let status = filter.status.map(ProjectStatus::as_str);
    let condition = format!("{VISIBLE} AND (? IS NULL OR p.status = ?)");
    let total = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM projects p WHERE {condition}"
    )))
    .bind(tenant.tenant_id)
    .bind(tenant.sees_all_projects())
    .bind(tenant.membership_id)
    .bind(status)
    .bind(status)
    .fetch_one(&state.db)
    .await?;
    let data = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM projects p WHERE {condition} ORDER BY p.name, p.id LIMIT ? OFFSET ?"
    )))
    .bind(tenant.tenant_id)
    .bind(tenant.sees_all_projects())
    .bind(tenant.membership_id)
    .bind(status)
    .bind(status)
    .bind(paging.limit())
    .bind(paging.offset())
    .fetch_all(&state.db)
    .await?;
    Ok(Json(Page {
        data,
        meta: paging.meta(total),
    }))
}

/// Crea un proyecto en la organización activa
#[utoipa::path(post, path = "/projects", tag = "proyectos", security(("keycloak" = [])),
    params(("X-Tenant-Id" = Option<Uuid>, Header)), request_body = NewProject,
    responses((status = 201, body = Data<Project>), (status = 409, body = Problem)))]
async fn create(
    State(state): State<AppState>,
    tenant: TenantContext,
    Body(body): Body<NewProject>,
) -> ApiResult<(StatusCode, Json<Data<Project>>)> {
    tenant.require(Permission::ProjectCreate)?;
    let id = Id::new();
    sqlx::query("INSERT INTO projects (id, tenant_id, name, key_code) VALUES (?, ?, ?, ?)")
        .bind(id)
        .bind(tenant.tenant_id)
        .bind(text("name", &body.name, 150)?)
        .bind(key_code(&body.key_code)?)
        .execute(&state.db)
        .await
        .map_err(taken)?;
    let data = find(&state.db, &tenant, id).await?;
    Ok((StatusCode::CREATED, Json(Data { data })))
}

/// Un proyecto
#[utoipa::path(get, path = "/projects/{id}", tag = "proyectos", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Data<Project>), (status = 404, body = Problem)))]
async fn get(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
) -> ApiResult<Json<Data<Project>>> {
    tenant.require(Permission::ProjectRead)?;
    let data = find(&state.db, &tenant, id).await?;
    Ok(Json(Data { data }))
}

/// Cambia nombre, clave o estado
#[utoipa::path(patch, path = "/projects/{id}", tag = "proyectos", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)), request_body = ProjectPatch,
    responses((status = 200, body = Data<Project>), (status = 404, body = Problem), (status = 409, body = Problem)))]
async fn update(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
    Body(body): Body<ProjectPatch>,
) -> ApiResult<Json<Data<Project>>> {
    tenant.require(Permission::ProjectUpdate)?;
    find(&state.db, &tenant, id).await?;
    let name = body.name.map(|v| text("name", &v, 150)).transpose()?;
    let key = body.key_code.map(|v| key_code(&v)).transpose()?;
    sqlx::query(
        "UPDATE projects SET name = COALESCE(?, name), key_code = COALESCE(?, key_code),
                status = COALESCE(?, status) WHERE id = ?",
    )
    .bind(name)
    .bind(key)
    .bind(body.status.map(ProjectStatus::as_str))
    .bind(id)
    .execute(&state.db)
    .await
    .map_err(taken)?;
    let data = find(&state.db, &tenant, id).await?;
    Ok(Json(Data { data }))
}

/// Elimina un proyecto (se conserva en la base)
#[utoipa::path(delete, path = "/projects/{id}", tag = "proyectos", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 204), (status = 404, body = Problem)))]
async fn remove(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::ProjectDelete)?;
    find(&state.db, &tenant, id).await?;
    sqlx::query("UPDATE projects SET deleted_at = NOW() WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Personas asignadas al proyecto
#[utoipa::path(get, path = "/projects/{id}/members", tag = "proyectos", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Data<Vec<ProjectMember>>), (status = 404, body = Problem)))]
async fn members(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
) -> ApiResult<Json<Data<Vec<ProjectMember>>>> {
    tenant.require(Permission::ProjectRead)?;
    find(&state.db, &tenant, id).await?;
    let data = sqlx::query_as(
        "SELECT m.id AS membership_id, s.full_name, s.avatar_url, m.role, a.assigned_at
         FROM project_assignments a
         JOIN memberships m ON m.id = a.membership_id AND m.is_active = 1
         JOIN staff s ON s.id = m.staff_id
         WHERE a.project_id = ? ORDER BY s.full_name, m.id",
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(Data { data }))
}

/// Asigna un miembro al proyecto; repetirlo no cambia nada
#[utoipa::path(put, path = "/projects/{id}/members/{membership_id}", tag = "proyectos", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("membership_id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 204), (status = 404, body = Problem)))]
async fn assign(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path((id, membership_id)): Path<(Id, Id)>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::ProjectUpdate)?;
    find(&state.db, &tenant, id).await?;
    require_member(&state.db, tenant.tenant_id, membership_id).await?;
    sqlx::query("INSERT IGNORE INTO project_assignments (project_id, membership_id) VALUES (?, ?)")
        .bind(id)
        .bind(membership_id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Quita a un miembro del proyecto
#[utoipa::path(delete, path = "/projects/{id}/members/{membership_id}", tag = "proyectos", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("membership_id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 204), (status = 404, body = Problem)))]
async fn unassign(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path((id, membership_id)): Path<(Id, Id)>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::ProjectUpdate)?;
    find(&state.db, &tenant, id).await?;
    sqlx::query("DELETE FROM project_assignments WHERE project_id = ? AND membership_id = ?")
        .bind(id)
        .bind(membership_id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// La membresía debe estar activa y ser de la misma organización.
pub async fn require_member(db: &MySqlPool, tenant: Id, membership: Id) -> ApiResult<()> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM memberships WHERE id = ? AND tenant_id = ? AND is_active = 1",
    )
    .bind(membership)
    .bind(tenant)
    .fetch_optional(db)
    .await?;
    found
        .map(|_| ())
        .ok_or_else(|| AppError::NotFound("El miembro no existe en esta organización.".into()))
}

#[cfg(test)]
mod tests {
    use super::key_code;

    #[test]
    fn accepts_keys_the_webhook_understands() {
        assert_eq!(key_code(" web-ui ").ok().as_deref(), Some("WEB-UI"));
        assert!(key_code("API-V2").is_ok());
        for bad in ["2WEB", "WEB-", "WEB_UI", "WEB-2", "ÑU", ""] {
            assert!(key_code(bad).is_err(), "{bad}");
        }
    }
}
