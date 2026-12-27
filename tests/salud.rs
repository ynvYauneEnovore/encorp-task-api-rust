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

#[sqlx::test]
async fn publica_el_contrato_con_los_valores_que_responde(db: MySqlPool) {
    let api = Api::new(db).await;
    let (status, contract) = api.get("/openapi.json").await;
    let schemas = &contract["components"]["schemas"];
    assert_eq!(status, StatusCode::OK);
    assert_eq!(schemas["TaskStatus"]["enum"][2], "IN_PROGRESS");
    assert_eq!(schemas["Permission"]["enum"][0], "tenant:update");
    // Los comentarios de tareas y los del blog son tipos distintos.
    assert!(schemas["Comment"]["properties"]["content"].is_object());
    for kind in ["Channel", "Format", "Taxonomy"] {
        assert!(schemas[kind].is_object(), "falta {kind}");
    }
    assert!(schemas["WebComment"].is_object() && schemas["NewWebComment"].is_object());

    let mut ids = std::collections::HashSet::new();
    for (path, operations) in contract["paths"].as_object().unwrap() {
        for operation in operations.as_object().unwrap().values() {
            let id = operation["operationId"].as_str().unwrap();
            assert!(ids.insert(id), "{id} repetido en {path}");
        }
    }
}
