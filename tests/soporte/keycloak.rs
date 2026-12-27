//! Un Keycloak de mentira: publica llaves y firma tokens.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use aws_lc_rs::{
    encoding::AsDer,
    rsa::{KeyPair, KeySize},
    signature::KeyPair as _,
};
use axum::{Json, Router, routing::get};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use chrono::Utc;
use encorp_task_api::{auth::TokenVerifier, config::KeycloakConfig};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde_json::{Value, json};

pub struct Keycloak {
    issuer: String,
    key: EncodingKey,
    /// Veces que la API pidió las llaves.
    pub hits: Arc<AtomicUsize>,
}

fn new_key() -> (EncodingKey, Value) {
    let pair = KeyPair::generate(KeySize::Rsa2048).unwrap();
    let der = pair.as_der().unwrap();
    let pem = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        STANDARD.encode(der.as_ref())
    );
    let public = pair.public_key();
    let part = |bytes: &[u8]| URL_SAFE_NO_PAD.encode(bytes);
    let jwks = json!({ "keys": [{
        "kid": "k1", "kty": "RSA", "alg": "RS256", "use": "sig",
        "n": part(public.modulus().big_endian_without_leading_zero()),
        "e": part(public.exponent().big_endian_without_leading_zero()),
    }]});
    (EncodingKey::from_rsa_pem(pem.as_bytes()).unwrap(), jwks)
}

impl Keycloak {
    pub async fn start() -> Self {
        let (key, jwks) = new_key();
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = hits.clone();
        let router = Router::new().route(
            "/realms/etask/protocol/openid-connect/certs",
            get(move || {
                counter.fetch_add(1, Ordering::SeqCst);
                async move { Json(jwks) }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let issuer = format!("http://{}/realms/etask", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await });
        Self { issuer, key, hits }
    }

    /// Un Keycloak que no responde.
    pub fn offline() -> Self {
        Self {
            issuer: "http://127.0.0.1:1/realms/etask".into(),
            key: new_key().0,
            hits: Arc::default(),
        }
    }

    /// Dice ser el mismo emisor, pero firma con otra llave.
    pub fn impostor(&self) -> Self {
        Self {
            issuer: self.issuer.clone(),
            key: new_key().0,
            hits: Arc::default(),
        }
    }

    pub fn verifier(&self) -> TokenVerifier {
        TokenVerifier::new(&KeycloakConfig {
            issuer: self.issuer.clone(),
            allowed_clients: vec!["worker-ui".into()],
        })
        .unwrap()
    }

    pub fn claims(&self, subject: &str) -> Value {
        json!({
            "sub": subject, "iss": self.issuer, "typ": "Bearer", "azp": "worker-ui",
            "exp": Utc::now().timestamp() + 300,
            "email": format!("{subject}@test.dev"), "name": format!("Persona {subject}"),
        })
    }

    pub fn sign(&self, claims: &Value) -> String {
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some("k1".into());
        encode(&header, claims, &self.key).unwrap()
    }

    pub fn token(&self, subject: &str) -> String {
        self.sign(&self.claims(subject))
    }
}
