//! Reconstrucción del sitio público cuando cambia su contenido.

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::json;
use tokio::time::{MissedTickBehavior, interval, sleep};

use crate::{
    config::{ConfigError, RebuildConfig},
    id::Id,
    state::AppState,
};

const CHECK_EVERY: Duration = Duration::from_secs(5 * 60);

#[derive(Clone)]
pub struct Rebuild(Option<Arc<Inner>>);

struct Inner {
    config: RebuildConfig,
    http: reqwest::Client,
    reasons: Mutex<BTreeSet<&'static str>>,
}

impl Rebuild {
    pub fn new(config: Option<RebuildConfig>) -> Result<Self, ConfigError> {
        let Some(config) = config else {
            return Ok(Self(None));
        };
        let http = reqwest::Client::builder()
            .user_agent("worker-api")
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| ConfigError::Invalid("GITHUB_API_URL"))?;
        Ok(Self(Some(Arc::new(Inner {
            config,
            http,
            reasons: Mutex::default(),
        }))))
    }

    /// Pide reconstruir el sitio. Los cambios seguidos se juntan en una sola petición.
    pub fn request(&self, reason: &'static str) {
        let Some(inner) = self.0.clone() else {
            return;
        };
        let first = {
            let mut reasons = inner.reasons.lock().unwrap_or_else(|e| e.into_inner());
            let first = reasons.is_empty();
            reasons.insert(reason);
            first
        };
        if first {
            tokio::spawn(async move {
                sleep(inner.config.delay).await;
                inner.dispatch().await;
            });
        }
    }
}

impl Inner {
    async fn dispatch(&self) {
        let reasons = std::mem::take(&mut *self.reasons.lock().unwrap_or_else(|e| e.into_inner()));
        let RebuildConfig {
            api_url,
            token,
            repository,
            workflow,
            branch,
            ..
        } = &self.config;
        let response = self
            .http
            .post(format!(
                "{api_url}/repos/{repository}/actions/workflows/{workflow}/dispatches"
            ))
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .json(&json!({ "ref": branch }))
            .send()
            .await
            .and_then(reqwest::Response::error_for_status);
        match response {
            Ok(_) => tracing::info!(?reasons, "reconstrucción del sitio pedida"),
            Err(error) => {
                tracing::error!(error = %error.without_url(), "no se pudo pedir la reconstrucción del sitio");
            }
        }
    }
}

/// Pasa a publicados los artículos programados cuya fecha ya llegó.
pub async fn publish_due(state: &AppState) -> sqlx::Result<u64> {
    let due: Vec<Id> = sqlx::query_scalar(
        "SELECT DISTINCT tenant_id FROM web_posts WHERE status = 'scheduled' AND published_at <= UTC_TIMESTAMP()",
    )
    .fetch_all(&state.db)
    .await?;
    let mut published = 0;
    for tenant in due {
        published += sqlx::query(
            "UPDATE web_posts SET status = 'published'
             WHERE tenant_id = ? AND status = 'scheduled' AND published_at <= UTC_TIMESTAMP()",
        )
        .bind(tenant)
        .execute(&state.db)
        .await?
        .rows_affected();
        state.web.changed(tenant, "artículo programado");
    }
    Ok(published)
}

pub fn schedule(state: AppState) {
    tokio::spawn(async move {
        let mut ticks = interval(CHECK_EVERY);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            match publish_due(&state).await {
                Ok(0) => {}
                Ok(published) => tracing::info!(published, "artículos programados publicados"),
                Err(error) => {
                    tracing::error!(%error, "no se pudieron revisar los artículos programados")
                }
            }
        }
    });
}
