use std::{env, time::Duration};

use crate::id::Id;

/// Configuración leída del entorno. No implementa `Debug` para que ningún
/// secreto termine en los registros por accidente.
#[derive(Clone)]
pub struct Config {
    pub port: u16,
    pub cors_origins: Vec<String>,
    pub request_timeout: Duration,
    pub db: DbConfig,
    pub keycloak: KeycloakConfig,
    /// Dirección del panel, para los enlaces de los correos.
    pub app_url: String,
    /// `None` si no se configuró `SMTP_HOST`: no se envían correos.
    pub smtp: Option<SmtpConfig>,
    pub github: GithubConfig,
    /// `None` si no se configuró `GEMINI_API_KEY`: los commits no se explican.
    pub ai: Option<AiConfig>,
    pub push: PushConfig,
    pub web: WebConfig,
}

#[derive(Clone)]
pub struct WebConfig {
    /// Organización dueña del sitio público. Sin ella no hay rutas públicas de contenido.
    pub tenant: Option<Id>,
    /// Cuántos proxies propios agregan `X-Forwarded-For` delante de la API.
    pub trusted_proxies: usize,
    /// `None` si no se configuró `GITHUB_DISPATCH_TOKEN`: el sitio no se reconstruye solo.
    pub rebuild: Option<RebuildConfig>,
    pub spam: SpamConfig,
    /// Remitente de los agradecimientos y respuestas. Sin él no se envían.
    pub reply_from: Option<String>,
    /// Buzón que recibe los mensajes y comentarios nuevos.
    pub notify_email: Option<String>,
    pub brand: BrandConfig,
}

/// Cómo se presenta la organización del sitio en sus correos.
#[derive(Clone)]
pub struct BrandConfig {
    pub name: String,
    pub url: Option<String>,
    /// Enlace para escribir por WhatsApp.
    pub whatsapp: Option<String>,
    /// Línea libre al pie, por ejemplo dirección y teléfono.
    pub contact: Option<String>,
}

#[derive(Clone)]
pub struct SpamConfig {
    /// Sin secreto no se exige la verificación de Cloudflare Turnstile.
    pub turnstile_secret: Option<String>,
    pub turnstile_url: String,
    /// Sal de la huella de las direcciones. Sin ella no se guarda ninguna huella.
    pub ip_salt: Option<String>,
}

/// Workflow de GitHub que genera el sitio público.
#[derive(Clone)]
pub struct RebuildConfig {
    pub api_url: String,
    pub token: String,
    pub repository: String,
    pub workflow: String,
    pub branch: String,
    /// Espera para juntar varios cambios en una sola reconstrucción.
    pub delay: Duration,
}

#[derive(Clone)]
pub struct PushConfig {
    pub url: String,
    /// Solo si la cuenta de Expo exige autenticación para enviar.
    pub token: Option<String>,
}

#[derive(Clone)]
pub struct AiConfig {
    pub api_url: String,
    pub key: String,
    pub model: String,
}

#[derive(Clone)]
pub struct GithubConfig {
    pub api_url: String,
    /// Sin token no se puede importar historial ni listar repositorios.
    pub token: Option<String>,
    /// Sin secreto se rechazan todos los webhooks.
    pub webhook_secret: Option<String>,
}

#[derive(Clone)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    /// TLS desde el inicio de la conexión en lugar de STARTTLS.
    pub secure: bool,
    pub credentials: Option<(String, String)>,
    pub from: String,
    /// Puerto IMAP del mismo servidor, para guardar copias en Enviados.
    pub imap_port: u16,
}

#[derive(Clone)]
pub struct DbConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub database: String,
    pub max_connections: u32,
}

#[derive(Clone)]
pub struct KeycloakConfig {
    pub issuer: String,
    /// Clientes de Keycloak cuyos tokens se aceptan (claim `azp`).
    pub allowed_clients: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("falta la variable de entorno {0}")]
    Missing(&'static str),
    #[error("la variable de entorno {0} no es válida")]
    Invalid(&'static str),
}

type Lookup<'a> = &'a dyn Fn(&str) -> Option<String>;

fn required(get: Lookup, name: &'static str) -> Result<String, ConfigError> {
    get(name)
        .filter(|v| !v.trim().is_empty())
        .ok_or(ConfigError::Missing(name))
}

fn parsed<T: std::str::FromStr>(
    get: Lookup,
    name: &'static str,
    default: T,
) -> Result<T, ConfigError> {
    match get(name).filter(|v| !v.trim().is_empty()) {
        Some(value) => value.trim().parse().map_err(|_| ConfigError::Invalid(name)),
        None => Ok(default),
    }
}

fn optional(get: Lookup, name: &str) -> Option<String> {
    get(name).filter(|v| !v.trim().is_empty())
}

fn smtp(get: Lookup) -> Result<Option<SmtpConfig>, ConfigError> {
    let Some(host) = optional(get, "SMTP_HOST") else {
        return Ok(None);
    };
    let port = parsed(get, "SMTP_PORT", 587)?;
    let credentials = match optional(get, "SMTP_USER") {
        Some(user) => Some((user, required(get, "SMTP_PASSWORD")?)),
        None => None,
    };
    Ok(Some(SmtpConfig {
        host,
        port,
        secure: parsed(get, "SMTP_SECURE", port == 465)?,
        credentials,
        from: required(get, "SMTP_FROM")?,
        imap_port: parsed(get, "IMAP_PORT", 993)?,
    }))
}

fn web(get: Lookup, github: &str) -> Result<WebConfig, ConfigError> {
    let tenant = optional(get, "WEB_TENANT_ID")
        .map(|id| id.parse())
        .transpose()
        .map_err(|_| ConfigError::Invalid("WEB_TENANT_ID"))?;
    let rebuild = match optional(get, "GITHUB_DISPATCH_TOKEN") {
        Some(token) => Some(RebuildConfig {
            api_url: github.to_owned(),
            token,
            repository: required(get, "WEB_SITE_REPO")?,
            workflow: optional(get, "WEB_SITE_WORKFLOW").unwrap_or_else(|| "main.yml".into()),
            branch: optional(get, "WEB_SITE_REF").unwrap_or_else(|| "main".into()),
            delay: Duration::from_secs(parsed(get, "WEB_SITE_DELAY_SECONDS", 60)?),
        }),
        None => None,
    };
    Ok(WebConfig {
        tenant,
        trusted_proxies: parsed(get, "TRUSTED_PROXIES", 1)?,
        rebuild,
        spam: SpamConfig {
            turnstile_secret: optional(get, "TURNSTILE_SECRET"),
            turnstile_url: optional(get, "TURNSTILE_URL").unwrap_or_else(|| {
                "https://challenges.cloudflare.com/turnstile/v0/siteverify".into()
            }),
            ip_salt: optional(get, "WEB_IP_SALT"),
        },
        reply_from: optional(get, "WEB_REPLY_FROM"),
        notify_email: optional(get, "WEB_NOTIFY_EMAIL"),
        brand: brand(get)?,
    })
}

fn brand(get: Lookup) -> Result<BrandConfig, ConfigError> {
    let url = optional(get, "WEB_BRAND_URL").map(|url| url.trim_end_matches('/').to_owned());
    if url
        .as_ref()
        .is_some_and(|url| !url.starts_with("https://") && !url.starts_with("http://"))
    {
        return Err(ConfigError::Invalid("WEB_BRAND_URL"));
    }
    let whatsapp = match optional(get, "WEB_BRAND_WHATSAPP") {
        Some(phone) => {
            let digits = phone.replace(['+', ' ', '-'], "");
            if digits.len() < 8 || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(ConfigError::Invalid("WEB_BRAND_WHATSAPP"));
            }
            Some(format!("https://wa.me/{digits}"))
        }
        None => None,
    };
    Ok(BrandConfig {
        name: optional(get, "WEB_BRAND_NAME").unwrap_or_else(|| "WORKER".into()),
        url,
        whatsapp,
        contact: optional(get, "WEB_BRAND_CONTACT"),
    })
}

fn list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .collect()
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&|name| env::var(name).ok())
    }

    pub fn from_lookup(get: Lookup) -> Result<Self, ConfigError> {
        let base = required(get, "KEYCLOAK_AUTH_SERVER_URL")?;
        let realm = required(get, "KEYCLOAK_REALM")?;
        let clients = match get("KEYCLOAK_ALLOWED_CLIENTS").filter(|v| !v.trim().is_empty()) {
            Some(value) => list(&value),
            None => vec![required(get, "KEYCLOAK_CLIENT_ID")?],
        };
        let github_api =
            optional(get, "GITHUB_API_URL").unwrap_or_else(|| "https://api.github.com".into());
        Ok(Self {
            web: web(get, &github_api)?,
            port: parsed(get, "PORT", 3000)?,
            cors_origins: list(
                &get("CORS_ORIGINS").unwrap_or_else(|| "http://localhost:5173".into()),
            ),
            request_timeout: Duration::from_secs(parsed(get, "REQUEST_TIMEOUT_SECONDS", 30)?),
            db: DbConfig {
                host: required(get, "DB_HOST")?,
                port: parsed(get, "DB_PORT", 3306)?,
                username: required(get, "DB_USERNAME")?,
                password: get("DB_PASSWORD").unwrap_or_default(),
                database: required(get, "DB_DATABASE")?,
                max_connections: parsed(get, "DB_MAX_CONNECTIONS", 10)?,
            },
            keycloak: KeycloakConfig {
                issuer: format!("{}/realms/{}", base.trim_end_matches('/'), realm),
                allowed_clients: clients,
            },
            app_url: optional(get, "APP_URL")
                .unwrap_or_else(|| "http://localhost:5173".into())
                .trim_end_matches('/')
                .to_owned(),
            smtp: smtp(get)?,
            ai: optional(get, "GEMINI_API_KEY").map(|key| AiConfig {
                api_url: optional(get, "GEMINI_API_URL")
                    .unwrap_or_else(|| "https://generativelanguage.googleapis.com".into()),
                key,
                model: optional(get, "GEMINI_MODEL")
                    .unwrap_or_else(|| "gemini-flash-lite-latest".into()),
            }),
            push: PushConfig {
                url: optional(get, "EXPO_PUSH_URL")
                    .unwrap_or_else(|| "https://exp.host/--/api/v2/push/send".into()),
                token: optional(get, "EXPO_ACCESS_TOKEN"),
            },
            github: GithubConfig {
                api_url: github_api,
                token: optional(get, "GITHUB_PAT"),
                webhook_secret: optional(get, "GITHUB_WEBHOOK_SECRET"),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(name: &str) -> Option<String> {
        let value = match name {
            "KEYCLOAK_AUTH_SERVER_URL" => "https://auth.test/",
            "KEYCLOAK_REALM" => "etask",
            "KEYCLOAK_CLIENT_ID" => "ui",
            "DB_HOST" => "localhost",
            "DB_USERNAME" => "u",
            "DB_DATABASE" => "d",
            _ => return None,
        };
        Some(value.to_owned())
    }

    #[test]
    fn builds_issuer_and_defaults() {
        let config = Config::from_lookup(&lookup).ok().unwrap();
        assert_eq!(config.keycloak.issuer, "https://auth.test/realms/etask");
        assert_eq!(config.keycloak.allowed_clients, ["ui"]);
        assert_eq!(config.port, 3000);
    }

    #[test]
    fn rejects_missing_and_invalid_values() {
        let missing = Config::from_lookup(&|n| (n != "DB_HOST").then(|| lookup(n)).flatten());
        assert!(matches!(missing, Err(ConfigError::Missing("DB_HOST"))));
        let invalid = Config::from_lookup(&|n| {
            if n == "PORT" {
                Some("x".into())
            } else {
                lookup(n)
            }
        });
        assert!(matches!(invalid, Err(ConfigError::Invalid("PORT"))));
    }

    #[test]
    fn reads_the_brand() {
        let with = |name: &'static str, value: &'static str| {
            brand(&move |n| (n == name).then(|| value.to_owned()))
        };
        let plain = with("OTRA", "").ok().unwrap();
        assert_eq!((plain.name.as_str(), plain.whatsapp), ("WORKER", None));
        let phone = with("WEB_BRAND_WHATSAPP", "+591 7000-0000").ok().unwrap();
        assert_eq!(phone.whatsapp.unwrap(), "https://wa.me/59170000000");
        assert!(with("WEB_BRAND_WHATSAPP", "llámame").is_err());
        assert!(with("WEB_BRAND_URL", "javascript:alert(1)").is_err());
    }
}
