mod soporte;

use axum::http::StatusCode;
use serde_json::json;
use soporte::Api;
use sqlx::MySqlPool;

#[sqlx::test]
async fn registra_a_la_persona_una_sola_vez_y_actualiza_su_nombre(db: MySqlPool) {
    let api = Api::new(db).await;
    let (status, _) = api
        .call("GET", "/v1/me", Some(&api.keycloak.token("ana")), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (_, first) = api
        .call("PUT", "/v1/me", Some(&api.keycloak.token("ana")), None)
        .await;
    let mut claims = api.keycloak.claims("ana");
    claims["name"] = json!("Ana Renovada");
    let (_, second) = api
        .call("PUT", "/v1/me", Some(&api.keycloak.sign(&claims)), None)
        .await;
    assert_eq!(first["data"]["staff"]["id"], second["data"]["staff"]["id"]);
    assert_eq!(second["data"]["staff"]["full_name"], "Ana Renovada");
}

#[sqlx::test]
async fn no_deja_tomar_el_correo_de_otra_persona(db: MySqlPool) {
    let api = Api::new(db).await;
    api.call("PUT", "/v1/me", Some(&api.keycloak.token("ana")), None)
        .await;
    let mut claims = api.keycloak.claims("beto");
    claims["email"] = json!("ana@test.dev");
    let (status, body) = api
        .call("PUT", "/v1/me", Some(&api.keycloak.sign(&claims)), None)
        .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("email_in_use"))
    );
}

#[sqlx::test]
async fn muestra_solo_membresias_vigentes_con_sus_permisos(db: MySqlPool) {
    let api = Api::new(db).await;
    let (active, inactive, deleted) = (
        api.tenant("activa").await,
        api.tenant("inactiva").await,
        api.tenant("borrada").await,
    );
    let membership = api.member("ana", active, "VIEWER", true).await;
    api.member("ana", inactive, "ADMIN", false).await;
    api.member("ana", deleted, "ADMIN", true).await;
    sqlx::query("UPDATE tenants SET deleted_at = NOW() WHERE id = ?")
        .bind(deleted.hyphenated())
        .execute(&api.db)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO membership_permissions (membership_id, permission) VALUES (?, 'web:write')",
    )
    .bind(membership.hyphenated())
    .execute(&api.db)
    .await
    .unwrap();

    let (_, body) = api
        .call("GET", "/v1/me", Some(&api.keycloak.token("ana")), None)
        .await;
    let memberships = body["data"]["memberships"].as_array().unwrap();
    assert_eq!(memberships.len(), 1);
    assert_eq!(memberships[0]["tenant_id"], json!(active));
    assert_eq!(
        memberships[0]["permissions"],
        json!(["project:read", "task:read", "web:write"])
    );
}

#[sqlx::test]
async fn sin_token_no_hay_acceso(db: MySqlPool) {
    let api = Api::new(db).await;
    let (status, body) = api.call("GET", "/v1/me", None, None).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::UNAUTHORIZED, &json!("missing_token"))
    );
}
