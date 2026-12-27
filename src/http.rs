//! Piezas comunes de las rutas: extractores con errores uniformes y sobres de respuesta.

use axum::body::Bytes;
use axum::extract::{FromRequest, FromRequestParts, Multipart, Request};
use serde::{Deserialize, Deserializer, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::error::{ApiResult, AppError};

#[derive(FromRequest)]
#[from_request(via(axum::Json), rejection(AppError))]
pub struct Body<T>(pub T);

/// Formulario con archivos.
pub struct Form(Multipart);

/// Margen para las cabeceras del formulario; el archivo se mide aparte.
pub const FORM_OVERHEAD: usize = 64 * 1024;

pub struct File {
    pub name: String,
    /// Tipo que declara el cliente: puede no ser el real.
    pub mime: Option<String>,
    pub bytes: Bytes,
}

/// Formulario con un archivo en el campo `file`, para la documentación.
#[derive(ToSchema)]
#[allow(dead_code)]
pub struct Upload {
    #[schema(value_type = String, format = Binary)]
    file: Vec<u8>,
}

impl Form {
    /// El archivo del campo `file`, que no puede estar vacío ni superar `max` bytes.
    pub async fn file(mut self, max: usize) -> ApiResult<File> {
        let missing = || AppError::invalid("Envía un archivo en el campo file.");
        let field = loop {
            let field = self.0.next_field().await?.ok_or_else(missing)?;
            if field.name() == Some("file") {
                break field;
            }
        };
        let name = field.file_name().unwrap_or_default().to_owned();
        let mime = field.content_type().map(str::to_lowercase);
        let bytes = field.bytes().await?;
        if bytes.is_empty() {
            return Err(missing());
        }
        if bytes.len() > max {
            return Err(AppError::TooLarge);
        }
        Ok(File { name, mime, bytes })
    }
}

impl<S: Send + Sync> FromRequest<S> for Form {
    type Rejection = AppError;

    async fn from_request(request: Request, state: &S) -> ApiResult<Self> {
        Ok(Self(Multipart::from_request(request, state).await?))
    }
}

#[derive(FromRequestParts)]
#[from_request(via(axum::extract::Path), rejection(AppError))]
pub struct Path<T>(pub T);

#[derive(FromRequestParts)]
#[from_request(via(axum::extract::Query), rejection(AppError))]
pub struct Query<T>(pub T);

#[derive(Serialize, ToSchema)]
pub struct Data<T: ToSchema> {
    pub data: T,
}

#[derive(Serialize, ToSchema)]
pub struct Page<T: ToSchema> {
    pub data: Vec<T>,
    pub meta: PageMeta,
}

#[derive(Serialize, ToSchema)]
pub struct PageMeta {
    pub page: u32,
    pub limit: u32,
    pub total: i64,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Paging {
    /// Página, desde 1.
    pub page: Option<u32>,
    /// Elementos por página (máximo 100).
    pub limit: Option<u32>,
}

impl Paging {
    pub fn page(&self) -> u32 {
        self.page.unwrap_or(1).max(1)
    }

    pub fn limit(&self) -> u32 {
        self.limit.unwrap_or(25).clamp(1, 100)
    }

    pub fn offset(&self) -> u64 {
        u64::from(self.page() - 1) * u64::from(self.limit())
    }

    pub fn meta(&self, total: i64) -> PageMeta {
        PageMeta {
            page: self.page(),
            limit: self.limit(),
            total,
        }
    }
}

/// Texto obligatorio, sin espacios sobrantes y con un largo máximo.
pub fn text(field: &str, value: &str, max: usize) -> ApiResult<String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(AppError::invalid(format!(
            "El campo {field} es obligatorio."
        )));
    }
    if value.chars().count() > max {
        return Err(AppError::invalid(format!(
            "El campo {field} supera los {max} caracteres."
        )));
    }
    Ok(value.to_owned())
}

/// Para `Option<Option<T>>` en un PATCH: distingue «no vino» de «vino en null».
pub fn nullable<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::deserialize(deserializer).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_trimmed_and_limited() {
        assert_eq!(text("nombre", "  ñandú ", 5).ok().as_deref(), Some("ñandú"));
        assert!(text("nombre", "   ", 5).is_err());
        assert!(text("nombre", "seis66", 5).is_err());
    }

    #[test]
    fn nullable_tells_absent_from_null() {
        #[derive(Deserialize)]
        struct Patch {
            #[serde(default, deserialize_with = "nullable")]
            due: Option<Option<u8>>,
        }
        let due = |json| serde_json::from_str::<Patch>(json).unwrap().due;
        assert_eq!(due("{}"), None);
        assert_eq!(due(r#"{"due":null}"#), Some(None));
        assert_eq!(due(r#"{"due":3}"#), Some(Some(3)));
    }
}
