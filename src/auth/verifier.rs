use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use jsonwebtoken::{
    Algorithm, DecodingKey, Validation, decode, decode_header,
    jwk::{AlgorithmParameters, JwkSet, PublicKeyUse},
};
use serde::Deserialize;
use tokio::sync::{Mutex, RwLock};

use crate::{config::KeycloakConfig, error::AppError};

const KEYS_TTL: Duration = Duration::from_secs(3600);
const MIN_REFRESH: Duration = Duration::from_secs(30);
const INVALID: AppError =
    AppError::Unauthorized("invalid_token", "El token de acceso no es válido.");

#[derive(Debug, Default, Deserialize)]
pub struct RealmAccess {
    #[serde(default)]
    pub roles: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct Claims {
    pub sub: String,
    #[serde(default)]
    typ: Option<String>,
    #[serde(default)]
    azp: Option<String>,
    pub email: Option<String>,
    pub name: Option<String>,
    pub preferred_username: Option<String>,
    #[serde(default)]
    pub realm_access: RealmAccess,
}

#[derive(Default)]
struct KeyCache {
    keys: HashMap<String, DecodingKey>,
    fetched_at: Option<Instant>,
}

/// Verifica tokens de Keycloak con las llaves públicas del realm.
pub struct TokenVerifier {
    http: reqwest::Client,
    jwks_url: String,
    allowed_clients: Vec<String>,
    validation: Validation,
    cache: RwLock<KeyCache>,
    /// Momento del último intento; serializa las recargas.
    last_attempt: Mutex<Option<Instant>>,
}

impl TokenVerifier {
    pub fn new(config: &KeycloakConfig) -> Result<Self, reqwest::Error> {
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&[&config.issuer]);
        validation.set_required_spec_claims(&["exp", "iss", "sub"]);
        // Keycloak no pone el cliente en `aud`; se comprueba `azp` más abajo.
        validation.validate_aud = false;
        validation.validate_nbf = true;
        validation.leeway = 30;
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .build()?,
            jwks_url: format!("{}/protocol/openid-connect/certs", config.issuer),
            allowed_clients: config.allowed_clients.clone(),
            validation,
            cache: RwLock::default(),
            last_attempt: Mutex::default(),
        })
    }

    pub async fn verify(&self, token: &str) -> Result<Claims, AppError> {
        let header = decode_header(token).map_err(|_| INVALID)?;
        if header.alg != Algorithm::RS256 {
            return Err(INVALID);
        }
        let key = self.key(&header.kid.ok_or(INVALID)?).await?;
        let claims = decode::<Claims>(token, &key, &self.validation)
            .map_err(|_| INVALID)?
            .claims;
        // Descarta tokens de identidad y de refresco, y los emitidos para otras aplicaciones.
        let is_access = claims.typ.as_deref() == Some("Bearer");
        let known_client = claims
            .azp
            .as_ref()
            .is_some_and(|azp| self.allowed_clients.contains(azp));
        if is_access && known_client {
            Ok(claims)
        } else {
            Err(INVALID)
        }
    }

    async fn cached(&self, kid: &str) -> (Option<DecodingKey>, bool) {
        let cache = self.cache.read().await;
        let fresh = cache.fetched_at.is_some_and(|at| at.elapsed() < KEYS_TTL);
        (cache.keys.get(kid).cloned(), fresh)
    }

    async fn key(&self, kid: &str) -> Result<DecodingKey, AppError> {
        if let (Some(key), true) = self.cached(kid).await {
            return Ok(key);
        }
        self.refresh(kid).await;
        // Si Keycloak no responde se sigue usando la llave conocida.
        let (key, _) = self.cached(kid).await;
        match key {
            Some(key) => Ok(key),
            None if self.cache.read().await.fetched_at.is_none() => {
                Err(AppError::IdentityUnavailable)
            }
            None => Err(INVALID),
        }
    }

    async fn refresh(&self, kid: &str) {
        let mut last_attempt = self.last_attempt.lock().await;
        if let (Some(_), true) = self.cached(kid).await {
            return;
        }
        if last_attempt.is_some_and(|at| at.elapsed() < MIN_REFRESH) {
            return;
        }
        *last_attempt = Some(Instant::now());
        match self.fetch().await {
            Ok(keys) => {
                *self.cache.write().await = KeyCache {
                    keys,
                    fetched_at: Some(Instant::now()),
                };
            }
            Err(error) => {
                tracing::warn!(%error, "no se pudieron obtener las llaves de Keycloak");
            }
        }
    }

    async fn fetch(&self) -> Result<HashMap<String, DecodingKey>, reqwest::Error> {
        let set: JwkSet = self
            .http
            .get(&self.jwks_url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(set
            .keys
            .iter()
            .filter(|jwk| matches!(jwk.algorithm, AlgorithmParameters::RSA(_)))
            .filter(|jwk| {
                matches!(
                    jwk.common.public_key_use,
                    None | Some(PublicKeyUse::Signature)
                )
            })
            .filter_map(|jwk| Some((jwk.common.key_id.clone()?, DecodingKey::from_jwk(jwk).ok()?)))
            .collect())
    }
}
