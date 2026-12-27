use std::sync::Arc;

use sqlx::MySqlPool;

use crate::{
    auth::TokenVerifier,
    config::{Config, ConfigError},
    mail::Mailer,
    realtime::Realtime,
};

#[derive(Clone)]
pub struct AppState {
    pub db: MySqlPool,
    pub verifier: Arc<TokenVerifier>,
    pub realtime: Realtime,
    pub mailer: Mailer,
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
            app_url: config.app_url.as_str().into(),
            db,
            verifier,
        })
    }
}
