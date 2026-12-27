use axum::{
    Json,
    extract::{
        multipart::{MultipartError, MultipartRejection},
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use utoipa::ToSchema;

pub type ApiResult<T> = Result<T, AppError>;

/// Error de la API. `code` es estable y pensado para el cliente; `detail` es
/// texto para personas y puede cambiar.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("{1}")]
    BadRequest(&'static str, String),
    #[error("{1}")]
    Unauthorized(&'static str, &'static str),
    #[error("{1}")]
    Forbidden(&'static str, String),
    #[error("{0}")]
    NotFound(String),
    #[error("{1}")]
    Conflict(&'static str, String),
    /// Falló o falta configurar un servicio externo.
    #[error("{1}")]
    Upstream(&'static str, String),
    #[error("El archivo supera el tamaño permitido.")]
    TooLarge,
    #[error("servicio de identidad no disponible")]
    IdentityUnavailable,
    #[error("error de base de datos")]
    Database(#[from] sqlx::Error),
    #[error("Demasiadas solicitudes. Intenta en un minuto.")]
    TooManyRequests,
    #[error("error interno")]
    Internal(Box<dyn std::error::Error + Send + Sync>),
}

/// Cuerpo de error según RFC 9457 (`application/problem+json`).
#[derive(Serialize, ToSchema)]
pub struct Problem {
    #[schema(example = 403)]
    pub status: u16,
    #[schema(example = "Forbidden")]
    pub title: String,
    #[schema(example = "permission_denied")]
    pub code: String,
    pub detail: String,
}

impl AppError {
    /// Un dato de la petición no cumple las reglas.
    pub fn invalid(detail: impl Into<String>) -> Self {
        Self::BadRequest("validation_failed", detail.into())
    }

    /// Convierte una clave repetida en un conflicto y deja igual los demás errores.
    pub fn duplicate(error: sqlx::Error, code: &'static str, detail: &str) -> Self {
        match error.as_database_error() {
            Some(e) if e.is_unique_violation() => Self::Conflict(code, detail.into()),
            _ => Self::Database(error),
        }
    }

    fn parts(&self) -> (StatusCode, &'static str) {
        match self {
            Self::BadRequest(code, _) => (StatusCode::BAD_REQUEST, code),
            Self::Unauthorized(code, _) => (StatusCode::UNAUTHORIZED, code),
            Self::Forbidden(code, _) => (StatusCode::FORBIDDEN, code),
            Self::NotFound(_) => (StatusCode::NOT_FOUND, "not_found"),
            Self::Conflict(code, _) => (StatusCode::CONFLICT, code),
            Self::Upstream(code, _) => (StatusCode::BAD_GATEWAY, code),
            Self::TooLarge => (StatusCode::PAYLOAD_TOO_LARGE, "file_too_large"),
            Self::TooManyRequests => (StatusCode::TOO_MANY_REQUESTS, "too_many_requests"),
            Self::IdentityUnavailable => (StatusCode::SERVICE_UNAVAILABLE, "identity_unavailable"),
            Self::Database(_) | Self::Internal(_) => {
                (StatusCode::INTERNAL_SERVER_ERROR, "internal_error")
            }
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, code) = self.parts();
        let detail = match &self {
            Self::Database(error) => {
                tracing::error!(%error, "error de base de datos");
                "Error interno. Intenta de nuevo.".to_owned()
            }
            Self::Internal(error) => {
                tracing::error!(%error, "error interno");
                "Error interno. Intenta de nuevo.".to_owned()
            }
            other => other.to_string(),
        };
        problem(status, code, detail)
    }
}

pub fn problem(status: StatusCode, code: &str, detail: String) -> Response {
    let body = Problem {
        status: status.as_u16(),
        title: status.canonical_reason().unwrap_or("Error").to_owned(),
        code: code.to_owned(),
        detail,
    };
    let mut response = (status, Json(body)).into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    if status == StatusCode::UNAUTHORIZED {
        headers.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    }
    response
}

impl From<JsonRejection> for AppError {
    fn from(rejection: JsonRejection) -> Self {
        Self::BadRequest("invalid_body", rejection.body_text())
    }
}

impl From<MultipartRejection> for AppError {
    fn from(rejection: MultipartRejection) -> Self {
        Self::BadRequest("invalid_body", rejection.body_text())
    }
}

impl From<MultipartError> for AppError {
    fn from(error: MultipartError) -> Self {
        if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            return Self::TooLarge;
        }
        Self::BadRequest("invalid_body", error.body_text())
    }
}

impl From<PathRejection> for AppError {
    fn from(rejection: PathRejection) -> Self {
        Self::BadRequest("invalid_path", rejection.body_text())
    }
}

impl From<QueryRejection> for AppError {
    fn from(rejection: QueryRejection) -> Self {
        Self::BadRequest("invalid_query", rejection.body_text())
    }
}
