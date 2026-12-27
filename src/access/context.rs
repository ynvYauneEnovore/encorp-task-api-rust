use std::{
    collections::BTreeSet,
    sync::{Arc, OnceLock},
};

use axum::{extract::FromRequestParts, http::request::Parts};
use uuid::Uuid;

use super::{Permission, Role};
use crate::{
    auth::CurrentUser,
    error::{ApiResult, AppError},
    staff::{self, MembershipSummary},
    state::AppState,
};

const TENANT_HEADER: &str = "x-tenant-id";

/// Hueco que la auditoría deja en la petición para conocer la organización resuelta.
#[derive(Clone, Default)]
pub struct TenantSlot(pub Arc<OnceLock<Uuid>>);

/// Organización activa de la petición y lo que la persona puede hacer en ella.
pub struct TenantContext {
    pub tenant_id: Uuid,
    pub staff_id: Uuid,
    /// `None` si un administrador de la plataforma entra sin ser miembro.
    pub membership_id: Option<Uuid>,
    pub role: Role,
    permissions: BTreeSet<Permission>,
}

impl TenantContext {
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

fn requested_tenant(parts: &Parts) -> ApiResult<Option<Uuid>> {
    let Some(value) = parts.headers.get(TENANT_HEADER) else {
        return Ok(None);
    };
    value
        .to_str()
        .ok()
        .and_then(|v| Uuid::parse_str(v.trim()).ok())
        .map(Some)
        .ok_or_else(|| {
            AppError::BadRequest("invalid_tenant", "X-Tenant-Id no es un UUID válido.".into())
        })
}

fn select(
    memberships: Vec<MembershipSummary>,
    requested: Option<Uuid>,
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

impl FromRequestParts<AppState> for TenantContext {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> ApiResult<Self> {
        let user = CurrentUser::from_request_parts(parts, state).await?;
        let requested = requested_tenant(parts)?;
        let staff = staff::find_by_subject(&state.db, &user.subject)
            .await?
            .ok_or_else(|| {
                AppError::Forbidden(
                    "staff_not_registered",
                    "Tu usuario todavía no está registrado en WORKER.".into(),
                )
            })?;
        let memberships = staff::active_memberships(&state.db, staff.id).await?;

        let context = match select(memberships, requested)? {
            Some(m) => Self {
                tenant_id: m.tenant_id,
                staff_id: staff.id,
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
                    if user.platform_admin
                        && staff::tenant_exists(&state.db, tenant_id).await? =>
                {
                    Self {
                        tenant_id,
                        staff_id: staff.id,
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
        };

        if let Some(slot) = parts.extensions.get::<TenantSlot>() {
            let _ = slot.0.set(context.tenant_id);
        }
        Ok(context)
    }
}
