//! Límite de peticiones de las rutas que no piden sesión.

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::Mutex,
    time::{Duration, Instant},
};

use axum::{
    extract::{ConnectInfo, FromRequestParts},
    http::request::Parts,
};

use crate::{
    error::{ApiResult, AppError},
    state::AppState,
};

const MAX_KEYS: usize = 10_000;

pub struct RateLimiter {
    limit: u32,
    window: Duration,
    hits: Mutex<HashMap<String, (Instant, u32)>>,
}

impl RateLimiter {
    pub fn new(limit: u32, window: Duration) -> Self {
        Self {
            limit,
            window,
            hits: Mutex::default(),
        }
    }

    pub fn allow(&self, key: &str) -> bool {
        self.allow_at(key, Instant::now())
    }

    fn allow_at(&self, key: &str, now: Instant) -> bool {
        let mut hits = self.hits.lock().unwrap_or_else(|e| e.into_inner());
        if hits.len() >= MAX_KEYS {
            hits.retain(|_, (since, _)| now.duration_since(*since) < self.window);
            // Aún llena: se prefiere empezar de cero antes que crecer sin límite.
            if hits.len() >= MAX_KEYS {
                hits.clear();
            }
        }
        let (since, count) = hits.entry(key.to_owned()).or_insert((now, 0));
        if now.duration_since(*since) >= self.window {
            (*since, *count) = (now, 0);
        }
        *count += 1;
        *count <= self.limit
    }

    pub fn check(&self, key: &str) -> ApiResult<()> {
        if self.allow(key) {
            return Ok(());
        }
        Err(AppError::TooManyRequests)
    }
}

/// Dirección de quien hace la petición.
pub struct ClientIp(pub String);

/// Cada proxy agrega al final la dirección que vio: lo anterior lo puede inventar el cliente.
fn forwarded(header: &str, proxies: usize) -> Option<&str> {
    let ip = header.rsplit(',').nth(proxies.checked_sub(1)?)?.trim();
    (!ip.is_empty()).then_some(ip)
}

impl FromRequestParts<AppState> for ClientIp {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> ApiResult<Self> {
        let header = parts.headers.get_all("x-forwarded-for").iter().next_back();
        let ip = header
            .and_then(|value| forwarded(value.to_str().ok()?, state.web.trusted_proxies))
            .map(str::to_owned);
        let socket = parts.extensions.get::<ConnectInfo<SocketAddr>>();
        Ok(Self(
            ip.or_else(|| socket.map(|ConnectInfo(address)| address.ip().to_string()))
                .unwrap_or_else(|| "unknown".into()),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_per_key_and_starts_over_each_window() {
        let limiter = RateLimiter::new(2, Duration::from_secs(60));
        let now = Instant::now();
        assert!(limiter.allow_at("a", now) && limiter.allow_at("a", now));
        assert!(!limiter.allow_at("a", now));
        assert!(limiter.allow_at("b", now));
        assert!(limiter.allow_at("a", now + Duration::from_secs(60)));
    }

    #[test]
    fn ignores_addresses_invented_by_the_client() {
        assert_eq!(forwarded("9.9.9.9, 1.2.3.4", 1), Some("1.2.3.4"));
        assert_eq!(forwarded("9.9.9.9, 1.2.3.4, 10.0.0.1", 2), Some("1.2.3.4"));
        assert_eq!(forwarded("1.2.3.4", 0), None);
        assert_eq!(forwarded("1.2.3.4", 2), None);
    }
}
