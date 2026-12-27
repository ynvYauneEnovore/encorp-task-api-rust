//! Protección de los formularios públicos.

use std::{sync::Arc, time::Duration};

use aws_lc_rs::hmac;
use axum::http::{HeaderMap, header};
use serde::Deserialize;
use serde_json::{Value, json};
use utoipa::ToSchema;

use crate::{
    config::{ConfigError, SpamConfig},
    error::{ApiResult, AppError},
};

#[derive(Clone)]
pub struct SpamCheck {
    config: Arc<SpamConfig>,
    http: reqwest::Client,
}

#[derive(Deserialize, ToSchema)]
pub struct Proof {
    /// Campo oculto: una persona lo deja vacío y un robot lo llena.
    #[serde(default)]
    website: String,
    /// Respuesta de Cloudflare Turnstile, si está configurado.
    turnstile_token: Option<String>,
}

impl SpamCheck {
    pub fn new(config: SpamConfig) -> Result<Self, ConfigError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| ConfigError::Invalid("TURNSTILE_URL"))?;
        Ok(Self {
            config: Arc::new(config),
            http,
        })
    }

    /// Falso si es un robot: se le responde como si todo hubiera salido bien.
    pub async fn passes(&self, proof: &Proof, ip: &str) -> ApiResult<bool> {
        if !proof.website.trim().is_empty() {
            return Ok(false);
        }
        let Some(secret) = &self.config.turnstile_secret else {
            return Ok(true);
        };
        let token = proof
            .turnstile_token
            .as_deref()
            .filter(|token| (1..=4096).contains(&token.len()))
            .ok_or_else(|| AppError::invalid("Falta la verificación contra spam."))?;
        let body = json!({ "secret": secret, "response": token, "remoteip": ip });
        let answer = async {
            let response = self.http.post(&self.config.turnstile_url).json(&body);
            response.send().await?.json::<Value>().await
        };
        let answer = answer.await.map_err(|error| {
            tracing::error!(error = %error.without_url(), "Turnstile no respondió");
            AppError::Upstream(
                "spam_check_unavailable",
                "No se pudo verificar el formulario. Intenta de nuevo.".into(),
            )
        })?;
        if answer["success"] == true {
            return Ok(true);
        }
        Err(AppError::invalid(
            "La verificación contra spam no es válida.",
        ))
    }

    /// Huella de la dirección para reconocer abusos sin guardarla. Sin sal configurada no se guarda nada.
    pub fn fingerprint(&self, ip: &str) -> Option<String> {
        let salt = self.config.ip_salt.as_ref()?;
        let key = hmac::Key::new(hmac::HMAC_SHA256, salt.as_bytes());
        let tag = hmac::sign(&key, ip.as_bytes());
        Some(tag.as_ref().iter().map(|b| format!("{b:02x}")).collect())
    }
}

pub fn user_agent(headers: &HeaderMap) -> Option<String> {
    let agent = headers.get(header::USER_AGENT)?.to_str().ok()?;
    Some(agent.chars().take(255).collect())
}
