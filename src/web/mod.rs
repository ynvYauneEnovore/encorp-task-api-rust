//! Contenido del sitio público: lo que administra el equipo y lo que lee cualquiera.

mod comments;
mod email;
pub mod limits;
mod messages;
pub mod notice;
mod outbox;
mod posts;
pub mod rebuild;
mod site;
mod spam;
pub mod taxonomy;
mod testimonials;

use std::{sync::Arc, time::Duration};

use lettre::{Address, message::Mailbox};
use utoipa_axum::router::OpenApiRouter;

use crate::{
    config::{BrandConfig, ConfigError, WebConfig},
    error::{ApiResult, AppError},
    http::text,
    id::Id,
    state::AppState,
    text_enum,
};
use limits::RateLimiter;
use outbox::Outbox;
use rebuild::Rebuild;
use spam::SpamCheck;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(posts::router())
        .merge(taxonomy::router())
        .merge(testimonials::router())
        .merge(comments::router())
        .merge(messages::router())
        .merge(outbox::router())
}

/// Lo que consulta el sitio, sin sesión.
pub fn public_router() -> OpenApiRouter<AppState> {
    site::router()
        .merge(comments::public_router())
        .merge(messages::public_router())
}

text_enum! {
    pub enum WebLocale {
        Es => "es",
        En => "en",
        Pt => "pt",
        Fr => "fr",
        De => "de",
    }
}

#[derive(Clone)]
pub struct Web {
    /// Organización dueña del sitio público.
    tenant: Option<Id>,
    pub trusted_proxies: usize,
    reads: Arc<RateLimiter>,
    writes: Arc<RateLimiter>,
    spam: SpamCheck,
    outbox: Outbox,
    /// Buzón del equipo que recibe lo que llega desde el sitio.
    notify_email: Option<String>,
    brand: BrandConfig,
    rebuild: Rebuild,
}

impl Web {
    pub fn new(config: WebConfig) -> Result<Self, ConfigError> {
        let from: Option<Mailbox> = config
            .reply_from
            .map(|from| from.parse())
            .transpose()
            .map_err(|_| ConfigError::Invalid("WEB_REPLY_FROM"))?;
        Ok(Self {
            tenant: config.tenant,
            trusted_proxies: config.trusted_proxies,
            writes: Arc::new(RateLimiter::new(5, Duration::from_secs(60))),
            spam: SpamCheck::new(config.spam)?,
            outbox: Outbox::new(from),
            notify_email: config.notify_email,
            brand: config.brand,
            reads: Arc::new(RateLimiter::new(60, Duration::from_secs(60))),
            rebuild: Rebuild::new(config.rebuild)?,
        })
    }

    /// La organización del sitio; sin configurar, las rutas públicas no existen.
    pub fn site(&self) -> ApiResult<Id> {
        self.tenant
            .ok_or_else(|| AppError::NotFound("El sitio público no está configurado.".into()))
    }

    /// Avisa que cambió algo visible. Solo una organización tiene sitio público.
    pub fn changed(&self, tenant: Id, reason: &'static str) {
        if self.tenant == Some(tenant) {
            self.rebuild.request(reason);
        }
    }
}

/// Parte de una dirección: minúsculas sin tildes, números y guiones.
fn slug(value: &str, max: usize) -> ApiResult<String> {
    let value = text("slug", value, max)?;
    let valid = value.split('-').all(|part| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    });
    if !valid {
        return Err(AppError::invalid(
            "El slug solo admite minúsculas, números y guiones.",
        ));
    }
    Ok(value)
}

/// Texto opcional: vacío es lo mismo que no enviarlo.
fn optional(field: &str, value: Option<&String>, max: usize) -> ApiResult<Option<String>> {
    value
        .filter(|value| !value.trim().is_empty())
        .map(|value| text(field, value, max))
        .transpose()
}

fn email_address(value: &str) -> ApiResult<String> {
    let value = text("email", value, 160)?;
    // Con dominio completo: `alguien@casa` no llega a ninguna parte.
    let valid = value
        .parse::<Address>()
        .is_ok_and(|address| address.domain().contains('.'));
    if !valid {
        return Err(AppError::invalid("El correo no es válido."));
    }
    Ok(value)
}

/// Cada idioma aparece una vez y el español, que es el de respaldo, siempre está.
fn check_locales(locales: &[WebLocale]) -> ApiResult<()> {
    if !locales.contains(&WebLocale::Es) {
        return Err(AppError::invalid("La versión en español es obligatoria."));
    }
    let repeated = |(i, locale)| locales[..i].contains(locale);
    if locales.iter().enumerate().any(repeated) {
        return Err(AppError::invalid("Hay idiomas repetidos."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_plain() {
        assert_eq!(slug(" hola-2026 ", 20).ok().as_deref(), Some("hola-2026"));
        for value in [
            "",
            "Hola",
            "año",
            "a--b",
            "-a",
            "a/b",
            "demasiado-largo-20ab",
        ] {
            assert!(slug(value, 19).is_err(), "{value}");
        }
    }

    #[test]
    fn spanish_is_required_once() {
        use WebLocale::{En, Es};
        assert!(check_locales(&[En, Es]).is_ok());
        assert!(check_locales(&[En]).is_err());
        assert!(check_locales(&[Es, Es]).is_err());
    }
}
