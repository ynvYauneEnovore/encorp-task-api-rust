use std::{
    collections::BTreeSet,
    sync::{Arc, OnceLock},
};

use axum::{extract::FromRequestParts, http::request::Parts};
use sqlx::MySqlPool;

use super::{Permission, Role};
use crate::{
    auth::CurrentUser,
    error::{ApiResult, AppError},
    id::Id,
    staff::{self, MembershipSummary},
    state::AppState,
};

const TENANT_HEADER: &str = "x-tenant-id";

/// Hueco que la auditoría deja en la petición para conocer la organización resuelta.
#[derive(Clone, Default)]
pub struct TenantSlot(pub Arc<OnceLock<Id>>);

/// Organización activa de la petición y lo que la persona puede hacer en ella.
pub struct TenantContext {
    pub tenant_id: Id,
    pub staff_id: Id,
    pub staff_name: String,
    /// `None` si un administrador de la plataforma entra sin ser miembro.
    pub membership_id: Option<Id>,
    pub role: Role,
    permissions: BTreeSet<Permission>,
}

/// Quién hace algo dentro de una organización: una persona o un sistema externo.
#[derive(Clone)]
pub struct Actor {
    pub tenant_id: Id,
    pub staff_id: Option<Id>,
    pub name: String,
}

impl TenantContext {
    pub fn actor(&self) -> Actor {
        Actor {
            tenant_id: self.tenant_id,
            staff_id: Some(self.staff_id),
            name: self.staff_name.clone(),
        }
    }

    pub fn require(&self, permission: Permission) -> ApiResult<()> {
        if self.permissions.contains(&permission) {
            return Ok(());
        }
        Err(AppError::Forbidden(
            "permission_denied",
            format!("Necesitas el permiso {}.", permission.as_str()),
        ))
    }
}

impl TenantContext {
    /// Quien administra o coordina ve todos los proyectos; el resto, los asignados.
    pub fn sees_all_projects(&self) -> bool {
        matches!(self.role, Role::Admin | Role::Manager)
    }

    /// Lo que alguien publicó solo lo quita su autor o un administrador.
    pub fn require_owner(&self, owner: Id) -> ApiResult<()> {
        if self.role == Role::Admin || self.membership_id == Some(owner) {
            return Ok(());
        }
        Err(AppError::Forbidden(
            "not_owner",
            "Solo su autor o un administrador puede hacer esto.".into(),
        ))
    }

    /// Membresía propia, necesaria para firmar comentarios o registrar tiempo.
    pub fn membership(&self) -> ApiResult<Id> {
        self.membership_id.ok_or_else(|| {
            AppError::Forbidden(
                "membership_required",
                "Necesitas ser miembro de la organización para hacer esto.".into(),
            )
        })
    }
}

fn requested_tenant(parts: &Parts) -> ApiResult<Option<Id>> {
    let Some(value) = parts.headers.get(TENANT_HEADER) else {
        return Ok(None);
    };
    value
        .to_str()
        .ok()
        .and_then(|v| v.parse().ok())
        .map(Some)
        .ok_or_else(|| {
            AppError::BadRequest("invalid_tenant", "X-Tenant-Id no es un UUID válido.".into())
        })
}

fn select(
    memberships: Vec<MembershipSummary>,
    requested: Option<Id>,
) -> ApiResult<Option<MembershipSummary>> {
    match requested {
        Some(id) => Ok(memberships.into_iter().find(|m| m.tenant_id == id)),
        None if memberships.len() > 1 => Err(AppError::BadRequest(
            "tenant_required",
            "Perteneces a varias organizaciones: indica una en X-Tenant-Id.".into(),
        )),
        None => Ok(memberships.into_iter().next()),
    }
}

impl TenantContext {
    /// Comprueba a qué organización entra la persona y con qué permisos.
    pub async fn resolve(
        db: &MySqlPool,
        user: &CurrentUser,
        requested: Option<Id>,
    ) -> ApiResult<Self> {
        let staff = staff::find_by_subject(db, &user.subject)
            .await?
            .ok_or_else(|| {
                AppError::Forbidden(
                    "staff_not_registered",
                    "Tu usuario todavía no está registrado en WORKER.".into(),
                )
            })?;
        let memberships = staff::active_memberships(db, staff.id).await?;

        Ok(match select(memberships, requested)? {
            Some(m) => Self {
                tenant_id: m.tenant_id,
                staff_id: staff.id,
                staff_name: staff.full_name,
                membership_id: Some(m.membership_id),
                role: if user.platform_admin {
                    Role::Admin
                } else {
                    m.role
                },
                permissions: if user.platform_admin {
                    super::effective(Role::Admin, [])
                } else {
                    m.permissions
                },
            },
            None => match requested {
                Some(tenant_id)
                    if user.platform_admin && staff::tenant_exists(db, tenant_id).await? =>
                {
                    Self {
                        tenant_id,
                        staff_id: staff.id,
                        staff_name: staff.full_name,
                        membership_id: None,
                        role: Role::Admin,
                        permissions: super::effective(Role::Admin, []),
                    }
                }
                _ => {
                    return Err(AppError::Forbidden(
                        "no_active_membership",
                        "No tienes una membresía activa en esta organización.".into(),
                    ));
                }
            },
        })
    }
}

impl FromRequestParts<AppState> for TenantContext {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> ApiResult<Self> {
        let user = CurrentUser::from_request_parts(parts, state).await?;
        let context = Self::resolve(&state.db, &user, requested_tenant(parts)?).await?;
        if let Some(slot) = parts.extensions.get::<TenantSlot>() {
            let _ = slot.0.set(context.tenant_id);
        }
        Ok(context)
    }
}
