use axum::{
    Json,
    extract::{DefaultBodyLimit, State},
    http::{HeaderName, StatusCode, header},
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

/// Tipo real de la imagen según sus primeros bytes, sin fiarse del que declara el cliente.
pub fn image_type(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some("image/webp"),
        _ => None,
    }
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
    let file = form.file(MAX_BYTES).await?;
    let mime = image_type(&file.bytes)
        .ok_or_else(|| AppError::invalid("Formato no permitido. Usa PNG, JPG o WebP."))?;
    let mut tx = state.db.begin().await?;
    sqlx::query("REPLACE INTO staff_avatars (staff_id, mime_type, data) VALUES (?, ?, ?)")
        .bind(staff.id)
        .bind(mime)
        .bind(&file.bytes[..])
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
    let (mime, data): (String, Vec<u8>) =
        sqlx::query_as("SELECT mime_type, data FROM staff_avatars WHERE staff_id = ?")
            .bind(id)
            .fetch_optional(&state.db)
            .await?
            .ok_or_else(|| AppError::NotFound("Esta persona no tiene foto.".into()))?;
    let headers = [
        (header::CONTENT_TYPE, mime),
        (
            header::CACHE_CONTROL,
            "public, max-age=86400, immutable".into(),
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
        (
            HeaderName::from_static("cross-origin-resource-policy"),
            "cross-origin".into(),
        ),
    ];
    Ok((headers, data))
}

#[cfg(test)]
mod tests {
    use super::image_type;

    #[test]
    fn detects_images_by_content() {
        assert_eq!(image_type(b"\x89PNG\r\n\x1a\n"), Some("image/png"));
        assert_eq!(image_type(b"\xff\xd8\xff\xe0"), Some("image/jpeg"));
        assert_eq!(image_type(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(image_type(b"<svg onload=alert(1)>"), None);
        assert_eq!(image_type(b""), None);
    }
}
