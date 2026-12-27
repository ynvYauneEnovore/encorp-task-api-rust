use axum::{
    Json,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::IntoResponse,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, FromRow};
use utoipa::{IntoParams, ToSchema};

use crate::{
    access::{Permission, TenantContext},
    error::{ApiResult, AppError, Problem},
    http::{Data, Form, Path, Query},
    id::Id,
    state::AppState,
};

pub const MAX_BYTES: usize = 10 * 1024 * 1024;

#[derive(Serialize, ToSchema, FromRow)]
pub struct Attachment {
    pub id: Id,
    pub file_name: String,
    pub mime_type: String,
    pub size_bytes: i32,
    pub uploader_membership_id: Id,
    pub uploader_name: String,
    pub created_at: DateTime<Utc>,
}

#[derive(ToSchema)]
#[allow(dead_code)]
pub struct Upload {
    #[schema(value_type = String, format = Binary)]
    file: Vec<u8>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DownloadOptions {
    /// Muestra el archivo en el navegador si es una imagen, un PDF o texto.
    #[serde(default)]
    inline: bool,
}

const SELECT: &str =
    "SELECT a.id, a.file_name, a.mime_type, a.size_bytes, a.uploader_membership_id,
        s.full_name AS uploader_name, a.created_at
     FROM task_attachments a
     JOIN memberships m ON m.id = a.uploader_membership_id
     JOIN staff s ON s.id = m.staff_id";

fn not_found() -> AppError {
    AppError::NotFound("El archivo no existe.".into())
}

/// Nombre sin carpetas ni caracteres que un sistema de archivos rechaza.
fn safe_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = base
        .chars()
        .map(|c| {
            if c.is_control() || "\"<>|:*?".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim();
    let excess = clean.chars().count().saturating_sub(255);
    if clean.is_empty() {
        "archivo".into()
    } else {
        // Se recorta por el inicio para conservar la extensión.
        clean.chars().skip(excess).collect()
    }
}

fn disposition(name: &str, inline: bool) -> String {
    let kind = if inline { "inline" } else { "attachment" };
    let ascii: String = name
        .chars()
        .map(|c| {
            if (' '..='~').contains(&c) && c != '"' && c != '\\' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let encoded: String = name
        .bytes()
        .map(|b| match b {
            b if b.is_ascii_alphanumeric() || b"-._~".contains(&b) => char::from(b).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect();
    format!("{kind}; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
}

/// Tipos que el navegador puede mostrar sin ejecutar nada.
fn displayable(mime: &str) -> bool {
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "application/pdf" | "text/plain"
    )
}

/// Archivos adjuntos de una tarea, los más nuevos primero
#[utoipa::path(get, path = "/tasks/{id}/attachments", tag = "colaboración", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Data<Vec<Attachment>>), (status = 404, body = Problem)))]
pub async fn list(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(task_id): Path<Id>,
) -> ApiResult<Json<Data<Vec<Attachment>>>> {
    tenant.require(Permission::TaskRead)?;
    super::find(&state.db, &tenant, task_id).await?;
    let data = sqlx::query_as(AssertSqlSafe(format!(
        "{SELECT} WHERE a.task_id = ? ORDER BY a.created_at DESC, a.id DESC"
    )))
    .bind(task_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(Data { data }))
}

/// Adjunta un archivo de hasta 10 MB en el campo `file`
#[utoipa::path(post, path = "/tasks/{id}/attachments", tag = "colaboración", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    request_body(content = Upload, content_type = "multipart/form-data"),
    responses((status = 201, body = Data<Attachment>), (status = 400, body = Problem), (status = 413, body = Problem)))]
pub async fn upload(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(task_id): Path<Id>,
    Form(mut form): Form,
) -> ApiResult<(StatusCode, Json<Data<Attachment>>)> {
    tenant.require(Permission::TaskUpdate)?;
    let uploader = tenant.membership()?;
    super::find(&state.db, &tenant, task_id).await?;
    let missing = || AppError::invalid("Envía un archivo en el campo file.");
    let field = loop {
        let field = form.next_field().await?.ok_or_else(missing)?;
        if field.name() == Some("file") {
            break field;
        }
    };
    let file_name = safe_name(field.file_name().unwrap_or_default());
    let mime_type = field
        .content_type()
        .filter(|mime| mime.len() <= 120)
        .unwrap_or("application/octet-stream")
        .to_lowercase();
    let bytes = field.bytes().await?;
    if bytes.is_empty() {
        return Err(missing());
    }
    if bytes.len() > MAX_BYTES {
        return Err(AppError::TooLarge);
    }
    let id = Id::new();
    sqlx::query(
        "INSERT INTO task_attachments (id, task_id, uploader_membership_id, file_name, mime_type, size_bytes, data)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(task_id)
    .bind(uploader)
    .bind(file_name)
    .bind(mime_type)
    .bind(bytes.len() as i64)
    .bind(&bytes[..])
    .execute(&state.db)
    .await?;
    let data = sqlx::query_as(AssertSqlSafe(format!("{SELECT} WHERE a.id = ?")))
        .bind(id)
        .fetch_one(&state.db)
        .await?;
    Ok((StatusCode::CREATED, Json(Data { data })))
}

/// Descarga un archivo
#[utoipa::path(get, path = "/tasks/{id}/attachments/{attachment_id}", tag = "colaboración", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("attachment_id" = Uuid, Path), DownloadOptions, ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, content_type = "application/octet-stream"), (status = 404, body = Problem)))]
pub async fn download(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path((task_id, id)): Path<(Id, Id)>,
    Query(options): Query<DownloadOptions>,
) -> ApiResult<impl IntoResponse> {
    tenant.require(Permission::TaskRead)?;
    super::find(&state.db, &tenant, task_id).await?;
    let (name, mime, data): (String, String, Vec<u8>) = sqlx::query_as(
        "SELECT file_name, mime_type, data FROM task_attachments WHERE id = ? AND task_id = ?",
    )
    .bind(id)
    .bind(task_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(not_found)?;
    let value = |text: &str| {
        HeaderValue::from_str(text)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"))
    };
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, value(&mime));
    headers.insert(
        header::CONTENT_DISPOSITION,
        value(&disposition(&name, options.inline && displayable(&mime))),
    );
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, value("nosniff"));
    headers.insert(header::CACHE_CONTROL, value("private, no-store"));
    Ok((headers, data))
}

/// Elimina un archivo propio, o cualquiera si administras la organización
#[utoipa::path(delete, path = "/tasks/{id}/attachments/{attachment_id}", tag = "colaboración", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("attachment_id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub async fn remove(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path((task_id, id)): Path<(Id, Id)>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::TaskRead)?;
    super::find(&state.db, &tenant, task_id).await?;
    let uploader: Id = sqlx::query_scalar(
        "SELECT uploader_membership_id FROM task_attachments WHERE id = ? AND task_id = ?",
    )
    .bind(id)
    .bind(task_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(not_found)?;
    tenant.require_owner(uploader)?;
    sqlx::query("DELETE FROM task_attachments WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_lose_folders_and_forbidden_characters() {
        assert_eq!(safe_name("C:\\fotos\\a?b.png"), "a_b.png");
        assert_eq!(safe_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_name("  "), "archivo");
        assert!(safe_name(&format!("{}.pdf", "ñ".repeat(300))).ends_with(".pdf"));
    }

    #[test]
    fn disposition_is_ascii_and_keeps_the_real_name() {
        let value = disposition("año \"1\".pdf", false);
        assert_eq!(
            value,
            "attachment; filename=\"a_o _1_.pdf\"; filename*=UTF-8''a%C3%B1o%20%221%22.pdf"
        );
    }
}
