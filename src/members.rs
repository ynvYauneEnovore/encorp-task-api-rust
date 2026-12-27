use std::collections::BTreeSet;

use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, FromRow, MySqlConnection, MySqlPool};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    access::{Permission, Role, TenantContext},
    error::{ApiResult, AppError, Problem},
    http::{Body, Data, Page, Paging, Path, Query, text},
    id::Id,
    state::AppState,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, add))
        .routes(routes!(update, remove))
}

#[derive(Serialize, ToSchema)]
pub struct Member {
    pub id: Id,
    pub staff_id: Id,
    pub full_name: String,
    pub email: String,
    pub avatar_url: Option<String>,
    pub role: Role,
    pub is_active: bool,
    /// Permisos concedidos aparte de los del rol.
    pub extra_permissions: BTreeSet<Permission>,
    pub created_at: DateTime<Utc>,
}

#[derive(FromRow)]
struct MemberRow {
    id: Id,
    staff_id: Id,
    full_name: String,
    email: String,
    avatar_url: Option<String>,
    #[sqlx(try_from = "String")]
    role: Role,
    is_active: bool,
    extra: Option<String>,
    created_at: DateTime<Utc>,
}

impl From<MemberRow> for Member {
    fn from(row: MemberRow) -> Self {
        Self {
            id: row.id,
            staff_id: row.staff_id,
            full_name: row.full_name,
            email: row.email,
            avatar_url: row.avatar_url,
            role: row.role,
            is_active: row.is_active,
            extra_permissions: row
                .extra
                .unwrap_or_default()
                .split(',')
                .filter_map(|name| name.parse().ok())
                .collect(),
            created_at: row.created_at,
        }
    }
}

const SELECT: &str = "SELECT m.id, m.staff_id, s.full_name, s.email, s.avatar_url, m.role, m.is_active,
        (SELECT GROUP_CONCAT(p.permission) FROM membership_permissions p WHERE p.membership_id = m.id) AS extra,
        m.created_at
     FROM memberships m JOIN staff s ON s.id = m.staff_id
     WHERE m.tenant_id = ?";

async fn find(db: &MySqlPool, tenant: Id, id: Id) -> ApiResult<Member> {
    let row: Option<MemberRow> = sqlx::query_as(AssertSqlSafe(format!("{SELECT} AND m.id = ?")))
        .bind(tenant)
        .bind(id)
        .fetch_optional(db)
        .await?;
    row.map(Member::from).ok_or_else(not_found)
}

fn not_found() -> AppError {
    AppError::NotFound("El miembro no existe en esta organización.".into())
}

#[derive(Deserialize, ToSchema)]
pub struct NewMember {
    /// Correo de una persona que ya inició sesión alguna vez.
    #[schema(example = "ana@empresa.com")]
    email: String,
    role: Role,
    #[serde(default)]
    extra_permissions: BTreeSet<Permission>,
}

#[derive(Deserialize, ToSchema)]
pub struct MemberPatch {
    role: Option<Role>,
    is_active: Option<bool>,
    /// Reemplaza la lista completa.
    extra_permissions: Option<BTreeSet<Permission>>,
}

/// Bloquea a los administradores activos y exige que quede alguno además de `except`.
async fn ensure_other_admin(tx: &mut MySqlConnection, tenant: Id, except: Id) -> ApiResult<()> {
    let admins: Vec<Id> = sqlx::query_scalar(
        "SELECT id FROM memberships
         WHERE tenant_id = ? AND role = 'ADMIN' AND is_active = 1 FOR UPDATE",
    )
    .bind(tenant)
    .fetch_all(tx)
    .await?;
    // Si no era administrador activo, quitarlo no cambia nada.
    if admins.contains(&except) && admins.len() == 1 {
        return Err(AppError::Conflict(
            "last_admin",
            "La organización no puede quedarse sin administradores activos.".into(),
        ));
    }
    Ok(())
}

async fn replace_permissions(
    tx: &mut MySqlConnection,
    id: Id,
    permissions: &BTreeSet<Permission>,
) -> ApiResult<()> {
    sqlx::query("DELETE FROM membership_permissions WHERE membership_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    for permission in permissions {
        sqlx::query("INSERT INTO membership_permissions (membership_id, permission) VALUES (?, ?)")
            .bind(id)
            .bind(permission.as_str())
            .execute(&mut *tx)
            .await?;
    }
    Ok(())
}

/// Miembros de la organización activa
#[utoipa::path(get, path = "/members", tag = "miembros", security(("keycloak" = [])),
    params(Paging, ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Page<Member>), (status = 403, body = Problem)))]
async fn list(
    State(state): State<AppState>,
    tenant: TenantContext,
    Query(paging): Query<Paging>,
) -> ApiResult<Json<Page<Member>>> {
    tenant.require(Permission::MembershipRead)?;
    let total = sqlx::query_scalar("SELECT COUNT(*) FROM memberships WHERE tenant_id = ?")
        .bind(tenant.tenant_id)
        .fetch_one(&state.db)
        .await?;
    let rows: Vec<MemberRow> = sqlx::query_as(AssertSqlSafe(format!(
        "{SELECT} ORDER BY s.full_name, m.id LIMIT ? OFFSET ?"
    )))
    .bind(tenant.tenant_id)
    .bind(paging.limit())
    .bind(paging.offset())
    .fetch_all(&state.db)
    .await?;
    Ok(Json(Page {
        data: rows.into_iter().map(Member::from).collect(),
        meta: paging.meta(total),
    }))
}

/// Agrega a una persona a la organización activa
#[utoipa::path(post, path = "/members", tag = "miembros", security(("keycloak" = [])),
    params(("X-Tenant-Id" = Option<Uuid>, Header)), request_body = NewMember,
    responses((status = 201, body = Data<Member>), (status = 404, body = Problem), (status = 409, body = Problem)))]
async fn add(
    State(state): State<AppState>,
    tenant: TenantContext,
    Body(body): Body<NewMember>,
) -> ApiResult<(StatusCode, Json<Data<Member>>)> {
    tenant.require(Permission::MembershipManage)?;
    let staff_id: Id = sqlx::query_scalar("SELECT id FROM staff WHERE email = ?")
        .bind(text("email", &body.email, 150)?)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| {
            AppError::NotFound(
                "Nadie con ese correo ha iniciado sesión todavía. Pídele que entre una vez.".into(),
            )
        })?;
    let id = Id::new();
    let mut tx = state.db.begin().await?;
    sqlx::query(
        "INSERT INTO memberships (id, staff_id, tenant_id, role, is_active) VALUES (?, ?, ?, ?, 1)",
    )
    .bind(id)
    .bind(staff_id)
    .bind(tenant.tenant_id)
    .bind(body.role.as_str())
    .execute(&mut *tx)
    .await
    .map_err(|e| {
        AppError::duplicate(
            e,
            "already_member",
            "Esa persona ya es miembro de la organización.",
        )
    })?;
    replace_permissions(&mut tx, id, &body.extra_permissions).await?;
    tx.commit().await?;
    let data = find(&state.db, tenant.tenant_id, id).await?;
    Ok((StatusCode::CREATED, Json(Data { data })))
}

/// Cambia el rol, el estado o los permisos adicionales de un miembro
#[utoipa::path(patch, path = "/members/{id}", tag = "miembros", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)), request_body = MemberPatch,
    responses((status = 200, body = Data<Member>), (status = 404, body = Problem), (status = 409, body = Problem)))]
async fn update(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
    Body(body): Body<MemberPatch>,
) -> ApiResult<Json<Data<Member>>> {
    tenant.require(Permission::MembershipManage)?;
    find(&state.db, tenant.tenant_id, id).await?;
    let mut tx = state.db.begin().await?;
    if body.role.is_some_and(|role| role != Role::Admin) || body.is_active == Some(false) {
        ensure_other_admin(&mut tx, tenant.tenant_id, id).await?;
    }
    sqlx::query(
        "UPDATE memberships SET role = COALESCE(?, role), is_active = COALESCE(?, is_active)
         WHERE id = ? AND tenant_id = ?",
    )
    .bind(body.role.map(Role::as_str))
    .bind(body.is_active)
    .bind(id)
    .bind(tenant.tenant_id)
    .execute(&mut *tx)
    .await?;
    if let Some(permissions) = &body.extra_permissions {
        replace_permissions(&mut tx, id, permissions).await?;
    }
    tx.commit().await?;
    let data = find(&state.db, tenant.tenant_id, id).await?;
    state.realtime.disconnect(data.staff_id).await;
    Ok(Json(Data { data }))
}

/// Desactiva a un miembro; conserva sus tareas, comentarios y tiempos
#[utoipa::path(delete, path = "/members/{id}", tag = "miembros", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 204), (status = 404, body = Problem), (status = 409, body = Problem)))]
async fn remove(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::MembershipManage)?;
    let member = find(&state.db, tenant.tenant_id, id).await?;
    let mut tx = state.db.begin().await?;
    ensure_other_admin(&mut tx, tenant.tenant_id, id).await?;
    sqlx::query("UPDATE memberships SET is_active = 0 WHERE id = ? AND tenant_id = ?")
        .bind(id)
        .bind(tenant.tenant_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    state.realtime.disconnect(member.staff_id).await;
    Ok(StatusCode::NO_CONTENT)
}
