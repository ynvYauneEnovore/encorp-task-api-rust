use std::sync::Arc;

use sqlx::MySqlPool;

use crate::auth::TokenVerifier;

#[derive(Clone)]
pub struct AppState {
    pub db: MySqlPool,
    pub verifier: Arc<TokenVerifier>,
}
