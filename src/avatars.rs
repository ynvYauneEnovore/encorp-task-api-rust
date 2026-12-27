use axum::{
    Json,
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
    response::IntoResponse,
};
use chrono::Utc;
use utoipa_axum::{
    router::{OpenApiRouter, UtoipaMethodRouterExt},
    routes,
};

use crate::{
    auth::CurrentUser,
    error::{ApiResult, AppError, Problem},
    http::{Data, FORM_OVERHEAD, Form, Path, Upload},
    id::Id,
    images,
    staff::{self, Staff},
    state::AppState,
};

const MAX_BYTES: usize = 2 * 1024 * 1024;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(upload, remove).layer(DefaultBodyLimit::max(MAX_BYTES + FORM_OVERHEAD)))
}

/// Las fotos se piden desde etiquetas `<img>`, que no envían el token.
pub fn public_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(read))
}

/// Sube o reemplaza mi foto: PNG, JPG o WebP de hasta 2 MB
#[utoipa::path(put, path = "/me/avatar", tag = "me", security(("keycloak" = [])),
    request_body(content = Upload, content_type = "multipart/form-data"),
    responses((status = 200, body = Data<Staff>), (status = 400, body = Problem), (status = 413, body = Problem)))]
async fn upload(
    State(state): State<AppState>,
    user: CurrentUser,
    form: Form,
) -> ApiResult<Json<Data<Staff>>> {
    let staff = staff::require(&state.db, &user).await?;
    let (mime, data) = images::receive(form, MAX_BYTES).await?;
    let mut tx = state.db.begin().await?;
    sqlx::query("REPLACE INTO staff_avatars (staff_id, mime_type, data) VALUES (?, ?, ?)")
        .bind(staff.id)
        .bind(mime)
        .bind(data)
        .execute(&mut *tx)
        .await?;
    // La versión en la dirección hace que el navegador pida la foto nueva.
    let url = format!(
        "/staff/{}/avatar?v={}",
        staff.id,
        Utc::now().timestamp_millis()
    );
    sqlx::query("UPDATE staff SET avatar_url = ? WHERE id = ?")
        .bind(url)
        .bind(staff.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let data = staff::require(&state.db, &user).await?;
    Ok(Json(Data { data }))
}

/// Quita mi foto
#[utoipa::path(delete, path = "/me/avatar", tag = "me", security(("keycloak" = [])), responses((status = 204)))]
async fn remove(State(state): State<AppState>, user: CurrentUser) -> ApiResult<StatusCode> {
    let staff = staff::require(&state.db, &user).await?;
    let mut tx = state.db.begin().await?;
    sqlx::query("DELETE FROM staff_avatars WHERE staff_id = ?")
        .bind(staff.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE staff SET avatar_url = NULL WHERE id = ?")
        .bind(staff.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Foto de una persona (pública)
#[utoipa::path(get, path = "/staff/{id}/avatar", tag = "me", params(("id" = Uuid, Path)),
    responses((status = 200, content_type = "image/*"), (status = 404, body = Problem)))]
async fn read(State(state): State<AppState>, Path(id): Path<Id>) -> ApiResult<impl IntoResponse> {
    let photo = sqlx::query_as("SELECT mime_type, data FROM staff_avatars WHERE staff_id = ?")
        .bind(id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("Esta persona no tiene foto.".into()))?;
    Ok(images::respond(photo))
}
