use std::{env, time::Duration};

/// Configuración leída del entorno. No implementa `Debug` para que ningún
/// secreto termine en los registros por accidente.
#[derive(Clone)]
pub struct Config {
    pub port: u16,
    pub cors_origins: Vec<String>,
    pub request_timeout: Duration,
    pub db: DbConfig,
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
        Ok(Self {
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
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(name: &str) -> Option<String> {
        let value = match name {
            "DB_HOST" => "localhost",
            "DB_USERNAME" => "u",
            "DB_DATABASE" => "d",
            _ => return None,
        };
        Some(value.to_owned())
    }

    #[test]
    fn applies_defaults() {
        let config = Config::from_lookup(&lookup).ok().unwrap();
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
}
