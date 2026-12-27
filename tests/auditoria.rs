mod soporte;

use axum::http::StatusCode;
use serde_json::json;
use soporte::Api;
use sqlx::MySqlPool;
use uuid::Uuid;

async fn entry(api: &Api, tenant: Uuid, path: &str) {
    sqlx::query(
        "INSERT INTO audit_logs (id, tenant_id, method, entity, path, status_code)
         VALUES (?, ?, 'PUT', 'tasks', ?, 200)",
    )
    .bind(Uuid::now_v7().hyphenated())
    .bind(tenant.hyphenated())
    .bind(path)
    .execute(&api.db)
    .await
    .unwrap();
}

#[sqlx::test]
async fn cada_organizacion_ve_solo_su_auditoria(db: MySqlPool) {
    let api = Api::new(db).await;
    let (mine, other) = (api.tenant("mia").await, api.tenant("ajena").await);
    api.member("ana", mine, "ADMIN", true).await;
    entry(&api, mine, "/mia").await;
    entry(&api, other, "/ajena").await;
    let token = api.keycloak.token("ana");

    let (status, body) = api.call("GET", "/v1/audit", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["meta"]["total"], 1);
    assert_eq!(body["data"][0]["path"], "/mia");

    let (status, body) = api
        .call("GET", "/v1/audit", Some(&token), Some(other))
        .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::FORBIDDEN, &json!("no_active_membership"))
    );
}

#[sqlx::test]
async fn exige_el_permiso_y_elegir_organizacion(db: MySqlPool) {
    let api = Api::new(db).await;
    let (a, b) = (api.tenant("a").await, api.tenant("b").await);
    api.member("ana", a, "MANAGER", true).await;
    api.member("ana", b, "ADMIN", true).await;
    let token = api.keycloak.token("ana");

    let cases = [
        (None, StatusCode::BAD_REQUEST, "tenant_required"),
        (Some(a), StatusCode::FORBIDDEN, "permission_denied"),
    ];
    for (tenant, expected, code) in cases {
        let (status, body) = api.call("GET", "/v1/audit", Some(&token), tenant).await;
        assert_eq!((status, &body["code"]), (expected, &json!(code)));
    }
    let (status, _) = api.call("GET", "/v1/audit", Some(&token), Some(b)).await;
    assert_eq!(status, StatusCode::OK);
}

#[sqlx::test]
async fn el_administrador_de_plataforma_entra_a_cualquier_organizacion(db: MySqlPool) {
    let api = Api::new(db).await;
    let tenant = api.tenant("cliente").await;
    let mut claims = api.keycloak.claims("root");
    claims["realm_access"] = json!({ "roles": ["ADMIN"] });
    let token = api.keycloak.sign(&claims);
    api.call("PUT", "/v1/me", Some(&token), None).await;

    let (status, _) = api
        .call("GET", "/v1/audit", Some(&token), Some(tenant))
        .await;
    assert_eq!(status, StatusCode::OK);
    let missing = Some(Uuid::now_v7());
    let (status, _) = api.call("GET", "/v1/audit", Some(&token), missing).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[sqlx::test]
async fn registra_las_escrituras_y_no_las_lecturas(db: MySqlPool) {
    let api = Api::new(db).await;
    let token = api.keycloak.token("ana");
    api.call("PUT", "/v1/me", Some(&token), None).await;
    api.call("GET", "/v1/me", Some(&token), None).await;
    let rows: Vec<(String, String, String, i32)> =
        sqlx::query_as("SELECT actor_sub, method, entity, status_code FROM audit_logs")
            .fetch_all(&api.db)
            .await
            .unwrap();
    assert_eq!(rows, [("ana".into(), "PUT".into(), "me".into(), 200)]);
}
