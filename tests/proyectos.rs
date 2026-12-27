mod soporte;

use axum::http::StatusCode;
use serde_json::{Value, json};
use soporte::Api;
use sqlx::MySqlPool;

#[sqlx::test]
async fn cada_quien_ve_los_proyectos_que_le_tocan(db: MySqlPool) {
    let api = Api::new(db).await;
    let (tenant, other) = (api.tenant("mia").await, api.tenant("ajena").await);
    api.member("ana", tenant, "ADMIN", true).await;
    let beto = api.member("beto", tenant, "USER", true).await;
    api.member("caro", other, "ADMIN", true).await;
    let web = api.project("ana", tenant, "WEB").await;
    api.project("ana", tenant, "API").await;

    let total = async |who, tenant| {
        let (_, body) = api
            .act(who, tenant, "GET", "/v1/projects", Value::Null)
            .await;
        body["meta"]["total"].clone()
    };
    assert_eq!(total("ana", tenant).await, 2);
    assert_eq!(total("beto", tenant).await, 0);
    assert_eq!(total("caro", other).await, 0);

    let path = format!("/v1/projects/{web}");
    let (status, _) = api.act("beto", tenant, "GET", &path, Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let assign = format!("{path}/members/{beto}");
    for _ in 0..2 {
        let (status, _) = api.act("ana", tenant, "PUT", &assign, Value::Null).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    assert_eq!(total("beto", tenant).await, 1);
    let (_, body) = api
        .act(
            "beto",
            tenant,
            "GET",
            &format!("{path}/members"),
            Value::Null,
        )
        .await;
    assert_eq!(body["data"][0]["membership_id"], json!(beto));
}

#[sqlx::test]
async fn no_asigna_miembros_de_otra_organizacion(db: MySqlPool) {
    let api = Api::new(db).await;
    let (tenant, other) = (api.tenant("mia").await, api.tenant("ajena").await);
    api.member("ana", tenant, "ADMIN", true).await;
    let outsider = api.member("caro", other, "USER", true).await;
    let web = api.project("ana", tenant, "WEB").await;
    let path = format!("/v1/projects/{web}/members/{outsider}");
    let (status, _) = api.act("ana", tenant, "PUT", &path, Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn la_clave_es_unica_y_se_libera_al_eliminar(db: MySqlPool) {
    let api = Api::new(db).await;
    let tenant = api.tenant("mia").await;
    api.member("ana", tenant, "ADMIN", true).await;
    api.member("mario", tenant, "MANAGER", true).await;
    let web = api.project("ana", tenant, "WEB").await;
    let body = json!({ "name": "Otro", "key_code": "web" });

    let (status, error) = api
        .act("ana", tenant, "POST", "/v1/projects", body.clone())
        .await;
    assert_eq!(
        (status, &error["code"]),
        (StatusCode::CONFLICT, &json!("key_code_taken"))
    );
    let path = format!("/v1/projects/{web}");
    let (status, _) = api.act("mario", tenant, "DELETE", &path, Value::Null).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = api.act("ana", tenant, "DELETE", &path, Value::Null).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = api.act("ana", tenant, "POST", "/v1/projects", body).await;
    assert_eq!(status, StatusCode::CREATED);
}

#[sqlx::test]
async fn cambia_solo_lo_que_se_envia(db: MySqlPool) {
    let api = Api::new(db).await;
    let tenant = api.tenant("mia").await;
    api.member("ana", tenant, "ADMIN", true).await;
    let path = format!("/v1/projects/{}", api.project("ana", tenant, "WEB").await);
    let patch = json!({ "status": "ON_HOLD" });
    let (_, body) = api.act("ana", tenant, "PATCH", &path, patch).await;
    assert_eq!(body["data"]["status"], "ON_HOLD");
    assert_eq!(body["data"]["key_code"], "WEB");
    let (status, _) = api
        .act("ana", tenant, "PATCH", &path, json!({ "status": "X" }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
