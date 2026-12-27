mod soporte;

use axum::http::StatusCode;
use soporte::Api;
use sqlx::MySqlPool;

#[sqlx::test]
async fn informa_que_la_base_responde(db: MySqlPool) {
    let api = Api::new(db).await;
    for path in ["/health", "/health/ready", "/health/live"] {
        let (status, body) = api.get(path).await;
        assert_eq!(
            (status, body["status"].as_str()),
            (StatusCode::OK, Some("ok"))
        );
    }
}

#[sqlx::test]
async fn sin_base_deja_de_estar_lista_pero_sigue_viva(db: MySqlPool) {
    let api = Api::new(db).await;
    api.db.close().await;
    let (ready, _) = api.get("/health/ready").await;
    let (live, _) = api.get("/health/live").await;
    assert_eq!(ready, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(live, StatusCode::OK);
}

#[sqlx::test]
async fn una_ruta_inexistente_responde_con_el_formato_de_error(db: MySqlPool) {
    let api = Api::new(db).await;
    let (status, body) = api.get("/nada").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "route_not_found");
}
