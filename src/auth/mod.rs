mod verifier;

use axum::{
    extract::{FromRequestParts, Request, State},
    http::{header, request::Parts},
    middleware::Next,
    response::Response,
};

pub use verifier::{Claims, TokenVerifier};

use crate::{
    error::{ApiResult, AppError},
    state::AppState,
};

/// Rol de realm en Keycloak que administra toda la plataforma.
const PLATFORM_ADMIN_ROLE: &str = "ADMIN";

/// Persona autenticada, según su token de Keycloak.
#[derive(Clone, Debug)]
pub struct CurrentUser {
    pub subject: String,
    pub email: Option<String>,
    pub name: Option<String>,
    pub platform_admin: bool,
}

impl CurrentUser {
    pub fn require_platform_admin(&self) -> ApiResult<()> {
        if self.platform_admin {
            return Ok(());
        }
        Err(AppError::Forbidden(
            "platform_admin_required",
            "Solo la administración de la plataforma puede hacer esto.".into(),
        ))
    }
}

impl From<Claims> for CurrentUser {
    fn from(claims: Claims) -> Self {
        let filled = |v: Option<String>| v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        Self {
            platform_admin: claims
                .realm_access
                .roles
                .iter()
                .any(|role| role == PLATFORM_ADMIN_ROLE),
            subject: claims.sub,
            email: filled(claims.email),
            name: filled(claims.name).or_else(|| filled(claims.preferred_username)),
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for CurrentUser {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> ApiResult<Self> {
        parts
            .extensions
            .get::<Self>()
            .cloned()
            .ok_or(AppError::Unauthorized(
                "missing_token",
                "Falta el token de acceso.",
            ))
    }
}

/// Exige un token válido y deja a la persona en la petición.
pub async fn authenticate(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> ApiResult<Response> {
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, token)| token.trim())
        .ok_or(AppError::Unauthorized(
            "missing_token",
            "Falta el token de acceso.",
        ))?;
    let user = CurrentUser::from(state.verifier.verify(token).await?);
    request.extensions_mut().insert(user);
    Ok(next.run(request).await)
}
