use std::{sync::Arc, time::Duration};

use aws_lc_rs::hmac;
use chrono::{DateTime, Utc};
use reqwest::{Response, StatusCode};
use serde::Deserialize;

use crate::{
    config::{ConfigError, GithubConfig},
    error::{ApiResult, AppError},
};

const PER_PAGE: usize = 100;

#[derive(Clone)]
pub struct GithubClient {
    http: reqwest::Client,
    config: Arc<GithubConfig>,
}

#[derive(Deserialize)]
pub struct RemoteRepository {
    pub full_name: String,
    #[serde(default)]
    pub private: bool,
    pub description: Option<String>,
    pub pushed_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
pub struct RemoteCommit {
    pub sha: String,
    pub commit: CommitDetail,
}

#[derive(Deserialize)]
pub struct CommitDetail {
    #[serde(default)]
    pub message: String,
    pub author: Option<CommitAuthor>,
}

#[derive(Deserialize)]
pub struct CommitAuthor {
    pub name: Option<String>,
    pub date: Option<DateTime<Utc>>,
}

fn unreachable(error: reqwest::Error) -> AppError {
    tracing::warn!(error = %error.without_url(), "GitHub no respondió");
    AppError::Upstream("github_unavailable", "No se pudo consultar GitHub.".into())
}

impl GithubClient {
    pub fn new(config: GithubConfig) -> Result<Self, ConfigError> {
        let http = reqwest::Client::builder()
            .user_agent("worker-api")
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| ConfigError::Invalid("GITHUB_API_URL"))?;
        Ok(Self {
            http,
            config: Arc::new(config),
        })
    }

    /// La firma se comprueba sobre los bytes exactos que envió GitHub.
    pub fn signed_by_github(&self, body: &[u8], signature: &str) -> bool {
        let Some(secret) = &self.config.webhook_secret else {
            return false;
        };
        let Some(signature) = signature.strip_prefix("sha256=").and_then(decode_hex) else {
            return false;
        };
        let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
        hmac::verify(&key, body, &signature).is_ok()
    }

    async fn get(&self, path: &str, page: usize) -> ApiResult<Response> {
        let token = self.config.token.as_ref().ok_or_else(|| {
            AppError::Upstream(
                "github_not_configured",
                "Falta configurar GITHUB_PAT.".into(),
            )
        })?;
        let separator = if path.contains('?') { '&' } else { '?' };
        let url = format!(
            "{}{path}{separator}per_page={PER_PAGE}&page={page}",
            self.config.api_url
        );
        self.http
            .get(url)
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .map_err(unreachable)
    }

    fn check(response: Response) -> ApiResult<Response> {
        match response.status() {
            status if status.is_success() => Ok(response),
            StatusCode::UNAUTHORIZED => Err(AppError::Upstream(
                "github_token_rejected",
                "GitHub rechazó el token: es inválido o fue revocado.".into(),
            )),
            status => Err(AppError::Upstream(
                "github_error",
                format!("GitHub respondió con el estado {}.", status.as_u16()),
            )),
        }
    }

    /// Repositorios que el token puede ver, los de actividad más reciente primero.
    pub async fn repositories(&self) -> ApiResult<Vec<RemoteRepository>> {
        let mut all = Vec::new();
        for page in 1.. {
            let response = Self::check(self.get("/user/repos?sort=pushed", page).await?)?;
            let batch: Vec<RemoteRepository> = response.json().await.map_err(unreachable)?;
            let last = batch.len() < PER_PAGE;
            all.extend(batch);
            if last {
                break;
            }
        }
        Ok(all)
    }

    /// Una página del historial y si es la última.
    pub async fn commits(
        &self,
        repository: &str,
        page: usize,
    ) -> ApiResult<(Vec<RemoteCommit>, bool)> {
        let response = self
            .get(&format!("/repos/{repository}/commits"), page)
            .await?;
        // 409: el repositorio está vacío.
        if response.status() == StatusCode::CONFLICT {
            return Ok((Vec::new(), true));
        }
        let commits: Vec<RemoteCommit> =
            Self::check(response)?.json().await.map_err(unreachable)?;
        let last = commits.len() < PER_PAGE;
        Ok((commits, last))
    }
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(secret: Option<&str>) -> GithubClient {
        GithubClient::new(GithubConfig {
            api_url: "http://localhost".into(),
            token: None,
            webhook_secret: secret.map(Into::into),
        })
        .ok()
        .unwrap()
    }

    #[test]
    fn checks_the_signature_published_by_github() {
        // Ejemplo de la documentación de GitHub.
        let signature = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";
        let github = client(Some("It's a Secret to Everybody"));
        assert!(github.signed_by_github(b"Hello, World!", signature));
        assert!(!github.signed_by_github(b"Hello, World?", signature));
        for bad in ["", "sha256=", "sha256=zz", "sha256=ñ", "sha1=00"] {
            assert!(!github.signed_by_github(b"Hello, World!", bad), "{bad}");
        }
        assert!(!client(None).signed_by_github(b"Hello, World!", signature));
    }
}
