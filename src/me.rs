use axum::{Json, extract::State};
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    auth::CurrentUser,
    error::{ApiResult, AppError, Problem},
    http::Data,
    staff::{self, MembershipSummary, Staff},
    state::AppState,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(get_me, sync_me))
}

/// Lo que el frontend necesita al arrancar: quién soy, a qué organizaciones
/// pertenezco y qué puedo hacer en cada una.
#[derive(Serialize, ToSchema)]
pub struct Me {
    pub staff: Staff,
    pub platform_admin: bool,
    pub memberships: Vec<MembershipSummary>,
}

async fn load(state: &AppState, user: &CurrentUser, staff: Staff) -> ApiResult<Json<Data<Me>>> {
    let memberships = staff::active_memberships(&state.db, staff.id).await?;
    Ok(Json(Data {
        data: Me {
            staff,
            platform_admin: user.platform_admin,
            memberships,
        },
    }))
}

/// Perfil, organizaciones y permisos de la persona autenticada
#[utoipa::path(get, path = "/me", tag = "me", security(("keycloak" = [])),
    responses((status = 200, body = Data<Me>), (status = 401, body = Problem), (status = 404, body = Problem)))]
async fn get_me(State(state): State<AppState>, user: CurrentUser) -> ApiResult<Json<Data<Me>>> {
    let staff = staff::find_by_subject(&state.db, &user.subject)
        .await?
        .ok_or_else(|| AppError::NotFound("Tu usuario todavía no está registrado.".into()))?;
    load(&state, &user, staff).await
}

/// Registra o actualiza el perfil con los datos del token
#[utoipa::path(put, path = "/me", tag = "me", security(("keycloak" = [])),
    responses((status = 200, body = Data<Me>), (status = 401, body = Problem), (status = 409, body = Problem)))]
async fn sync_me(State(state): State<AppState>, user: CurrentUser) -> ApiResult<Json<Data<Me>>> {
    let staff = staff::sync_profile(&state.db, &user).await?;
    load(&state, &user, staff).await
}
