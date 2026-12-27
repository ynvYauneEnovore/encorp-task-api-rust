mod soporte;

use std::sync::atomic::Ordering;

use chrono::Utc;
use encorp_task_api::error::AppError;
use serde_json::json;
use soporte::keycloak::Keycloak;

fn is_invalid<T>(result: Result<T, AppError>) -> bool {
    matches!(result, Err(AppError::Unauthorized("invalid_token", _)))
}

#[tokio::test]
async fn acepta_un_token_valido_y_reutiliza_las_llaves() {
    let keycloak = Keycloak::start().await;
    let verifier = keycloak.verifier();
    for _ in 0..3 {
        let claims = verifier.verify(&keycloak.token("ana")).await.unwrap();
        assert_eq!(claims.sub, "ana");
    }
    assert_eq!(keycloak.hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn rechaza_tokens_que_no_corresponden() {
    let keycloak = Keycloak::start().await;
    let verifier = keycloak.verifier();
    let changes = [
        ("exp", json!(Utc::now().timestamp() - 120)),
        ("nbf", json!(Utc::now().timestamp() + 600)),
        ("iss", json!("https://otro.test/realms/etask")),
        ("typ", json!("ID")),
        ("azp", json!("otra-app")),
    ];
    for (claim, value) in changes {
        let mut claims = keycloak.claims("ana");
        claims[claim] = value;
        assert!(
            is_invalid(verifier.verify(&keycloak.sign(&claims)).await),
            "{claim}"
        );
    }
    assert!(is_invalid(verifier.verify("no-es-un-token").await));
}

#[tokio::test]
async fn rechaza_un_token_firmado_con_otra_llave() {
    let keycloak = Keycloak::start().await;
    let forged = keycloak.impostor().token("ana");
    assert!(is_invalid(keycloak.verifier().verify(&forged).await));
}

#[tokio::test]
async fn si_keycloak_no_responde_avisa_que_es_temporal() {
    let keycloak = Keycloak::offline();
    let result = keycloak.verifier().verify(&keycloak.token("ana")).await;
    assert!(matches!(result, Err(AppError::IdentityUnavailable)));
}
