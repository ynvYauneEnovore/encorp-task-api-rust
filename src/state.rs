use std::sync::Arc;

use sqlx::MySqlPool;

use crate::{
    ai::Ai,
    auth::TokenVerifier,
    config::{Config, ConfigError},
    github::GithubClient,
    mail::Mailer,
    push::Push,
    realtime::Realtime,
    web::Web,
};

#[derive(Clone)]
pub struct AppState {
    pub db: MySqlPool,
    pub verifier: Arc<TokenVerifier>,
    pub realtime: Realtime,
    pub mailer: Mailer,
    pub github: GithubClient,
    pub ai: Ai,
    pub push: Push,
    pub web: Web,
    pub app_url: Arc<str>,
}

impl AppState {
    pub fn new(
        config: &Config,
        db: MySqlPool,
        verifier: TokenVerifier,
    ) -> Result<Self, ConfigError> {
        let verifier = Arc::new(verifier);
        Ok(Self {
            realtime: Realtime::new(db.clone(), verifier.clone()),
            mailer: Mailer::new(config.smtp.as_ref())?,
            github: GithubClient::new(config.github.clone())?,
            ai: Ai::new(config.ai.clone())?,
            push: Push::new(config.push.clone())?,
            web: Web::new(config.web.clone())?,
            app_url: config.app_url.as_str().into(),
            db,
            verifier,
        })
    }
}
