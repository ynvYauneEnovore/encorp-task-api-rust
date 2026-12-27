use std::sync::Arc;

use sqlx::MySqlPool;

use crate::{auth::TokenVerifier, realtime::Realtime};

#[derive(Clone)]
pub struct AppState {
    pub db: MySqlPool,
    pub verifier: Arc<TokenVerifier>,
    pub realtime: Realtime,
}

impl AppState {
    pub fn new(db: MySqlPool, verifier: TokenVerifier) -> Self {
        let verifier = Arc::new(verifier);
        Self {
            realtime: Realtime::new(db.clone(), verifier.clone()),
            db,
            verifier,
        }
    }
}
