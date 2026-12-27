use std::collections::BTreeSet;

use serde::Serialize;
use sqlx::{FromRow, MySqlPool};
use utoipa::ToSchema;

use crate::{
    access::{Permission, Role, effective},
    auth::CurrentUser,
    error::{ApiResult, AppError},
    id::Id,
};

#[derive(Serialize, ToSchema, FromRow)]
pub struct Staff {
    pub id: Id,
    pub email: String,
    pub full_name: String,
    pub avatar_url: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct MembershipSummary {
    pub membership_id: Id,
    pub tenant_id: Id,
    pub tenant_name: String,
    pub role: Role,
    pub permissions: BTreeSet<Permission>,
}

pub async fn find_by_subject(db: &MySqlPool, subject: &str) -> sqlx::Result<Option<Staff>> {
    sqlx::query_as("SELECT id, email, full_name, avatar_url FROM staff WHERE keycloak_id = ?")
        .bind(subject)
        .fetch_optional(db)
        .await
}

/// Perfil de la persona autenticada, o 404 si todavía no se registró.
pub async fn require(db: &MySqlPool, user: &CurrentUser) -> ApiResult<Staff> {
    find_by_subject(db, &user.subject)
        .await?
        .ok_or_else(|| AppError::NotFound("Tu usuario todavía no está registrado.".into()))
}

pub async fn tenant_exists(db: &MySqlPool, id: Id) -> sqlx::Result<bool> {
    let found: Option<i32> =
        sqlx::query_scalar("SELECT 1 FROM tenants WHERE id = ? AND deleted_at IS NULL")
            .bind(id)
            .fetch_optional(db)
            .await?;
    Ok(found.is_some())
}

#[derive(FromRow)]
struct MembershipRow {
    id: Id,
    tenant_id: Id,
    tenant_name: String,
    #[sqlx(try_from = "String")]
    role: Role,
    extra: Option<String>,
}

/// Membresías activas en organizaciones que no fueron eliminadas.
pub async fn active_memberships(
    db: &MySqlPool,
    staff_id: Id,
) -> sqlx::Result<Vec<MembershipSummary>> {
    let rows: Vec<MembershipRow> = sqlx::query_as(
        "SELECT m.id, m.tenant_id, t.name AS tenant_name, m.role,
                (SELECT GROUP_CONCAT(p.permission) FROM membership_permissions p
                 WHERE p.membership_id = m.id) AS extra
         FROM memberships m
         JOIN tenants t ON t.id = m.tenant_id AND t.deleted_at IS NULL
         WHERE m.staff_id = ? AND m.is_active = 1
         ORDER BY t.name, m.id",
    )
    .bind(staff_id)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| MembershipSummary {
            membership_id: row.id,
            tenant_id: row.tenant_id,
            tenant_name: row.tenant_name,
            role: row.role,
            permissions: effective(row.role, row.extra.as_deref().unwrap_or("").split(',')),
        })
        .collect())
}

/// Registra a la persona o actualiza su nombre y correo con los del token.
pub async fn sync_profile(db: &MySqlPool, user: &CurrentUser) -> ApiResult<Staff> {
    let email = user.email.as_deref().ok_or_else(|| {
        AppError::BadRequest(
            "email_required",
            "Tu cuenta de Keycloak no tiene correo electrónico.".into(),
        )
    })?;
    let name: String = user
        .name
        .as_deref()
        .unwrap_or(email)
        .chars()
        .take(100)
        .collect();
    let existing = find_by_subject(db, &user.subject).await?;
    let result = match &existing {
        Some(staff) if staff.email == email && staff.full_name == name => None,
        Some(staff) => Some(
            sqlx::query("UPDATE staff SET email = ?, full_name = ? WHERE id = ?")
                .bind(email)
                .bind(&name)
                .bind(staff.id)
                .execute(db)
                .await,
        ),
        None => Some(
            sqlx::query(
                "INSERT INTO staff (id, keycloak_id, email, full_name) VALUES (?, ?, ?, ?)",
            )
            .bind(Id::new())
            .bind(&user.subject)
            .bind(email)
            .bind(&name)
            .execute(db)
            .await,
        ),
    };
    if let Some(Err(error)) = result {
        let duplicate = error
            .as_database_error()
            .is_some_and(|e| e.is_unique_violation());
        // Dos registros simultáneos de la misma persona: gana el primero.
        if duplicate
            && existing.is_none()
            && let Some(staff) = find_by_subject(db, &user.subject).await?
        {
            return Ok(staff);
        }
        return Err(if duplicate {
            AppError::Conflict(
                "email_in_use",
                "Ese correo ya pertenece a otra persona en WORKER.".into(),
            )
        } else {
            error.into()
        });
    }
    Ok(find_by_subject(db, &user.subject)
        .await?
        .ok_or(sqlx::Error::RowNotFound)?)
}
