mod soporte;

use axum::http::StatusCode;
use serde_json::{Value, json};
use soporte::Api;
use sqlx::MySqlPool;

#[sqlx::test]
async fn solo_la_plataforma_crea_organizaciones(db: MySqlPool) {
    let api = Api::new(db).await;
    let mut claims = api.keycloak.claims("root");
    claims["realm_access"] = json!({ "roles": ["ADMIN"] });
    let (root, ana) = (api.keycloak.sign(&claims), api.keycloak.token("ana"));
    for token in [&root, &ana] {
        api.call("PUT", "/v1/me", Some(token), None).await;
    }
    let body = json!({ "name": "Nueva", "subdomain": "Nueva" });

    let (status, _) = api
        .send("POST", "/v1/tenants", Some(&ana), None, Some(body.clone()))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, created) = api
        .send("POST", "/v1/tenants", Some(&root), None, Some(body.clone()))
        .await;
    assert_eq!(
        (status, &created["data"]["subdomain"]),
        (StatusCode::CREATED, &json!("nueva"))
    );
    let (status, repeated) = api
        .send("POST", "/v1/tenants", Some(&root), None, Some(body))
        .await;
    assert_eq!(
        (status, &repeated["code"]),
        (StatusCode::CONFLICT, &json!("subdomain_taken"))
    );

    let (_, me) = api.call("GET", "/v1/me", Some(&root), None).await;
    assert_eq!(me["data"]["memberships"][0]["role"], "ADMIN");
}

#[sqlx::test]
async fn un_administrador_no_toca_miembros_de_otra_organizacion(db: MySqlPool) {
    let api = Api::new(db).await;
    let (mine, other) = (api.tenant("mia").await, api.tenant("ajena").await);
    api.member("ana", mine, "ADMIN", true).await;
    let outsider = api.member("beto", other, "USER", true).await;

    let path = format!("/v1/members/{outsider}");
    for (method, body) in [
        ("PATCH", json!({ "role": "ADMIN" })),
        ("DELETE", Value::Null),
    ] {
        let (status, _) = api.act("ana", mine, method, &path, body).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}

#[sqlx::test]
async fn agrega_miembros_por_correo_con_permisos_adicionales(db: MySqlPool) {
    let api = Api::new(db).await;
    let (tenant, other) = (api.tenant("mia").await, api.tenant("otra").await);
    api.member("ana", tenant, "ADMIN", true).await;
    api.member("beto", other, "USER", true).await;
    let body =
        json!({ "email": "beto@test.dev", "role": "USER", "extra_permissions": ["web:write"] });

    let (status, created) = api
        .act("ana", tenant, "POST", "/v1/members", body.clone())
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["data"]["extra_permissions"], json!(["web:write"]));
    let (status, _) = api
        .act("ana", tenant, "POST", "/v1/members", body.clone())
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = api.act("beto", tenant, "POST", "/v1/members", body).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let unknown = json!({ "email": "nadie@test.dev", "role": "USER" });
    let (status, _) = api.act("ana", tenant, "POST", "/v1/members", unknown).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn nunca_queda_sin_administradores(db: MySqlPool) {
    let api = Api::new(db).await;
    let tenant = api.tenant("mia").await;
    let ana = api.member("ana", tenant, "ADMIN", true).await;
    let beto = api.member("beto", tenant, "USER", true).await;
    let path = format!("/v1/members/{ana}");

    for (method, body) in [
        ("PATCH", json!({ "role": "USER" })),
        ("PATCH", json!({ "is_active": false })),
        ("DELETE", Value::Null),
    ] {
        let (status, body) = api.act("ana", tenant, method, &path, body).await;
        assert_eq!(
            (status, &body["code"]),
            (StatusCode::CONFLICT, &json!("last_admin"))
        );
    }
    let promote = json!({ "role": "ADMIN" });
    let (status, _) = api
        .act(
            "ana",
            tenant,
            "PATCH",
            &format!("/v1/members/{beto}"),
            promote,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = api.act("ana", tenant, "DELETE", &path, Value::Null).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = api
        .act("ana", tenant, "GET", "/v1/members", Value::Null)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
