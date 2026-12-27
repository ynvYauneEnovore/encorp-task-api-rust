mod soporte;

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use serde_json::{Value, json};
use soporte::Api;
use sqlx::MySqlPool;

async fn upload(api: &Api, bytes: &[u8]) -> (StatusCode, Value) {
    let mut body = b"--limite\r\nContent-Disposition: form-data; name=\"file\"; filename=\"yo.png\"\r\nContent-Type: image/png\r\n\r\n".to_vec();
    body.extend_from_slice(bytes);
    body.extend_from_slice(b"\r\n--limite--\r\n");
    let request = Request::put("/v1/me/avatar")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", api.keycloak.token("ana")),
        )
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=limite")
        .body(Body::from(body))
        .unwrap();
    let (status, _, bytes) = api.raw(request).await;
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[sqlx::test]
async fn las_preferencias_se_guardan_por_partes(db: MySqlPool) {
    let api = Api::new(db).await;
    let tenant = api.tenant("mia").await;
    api.member("ana", tenant, "VIEWER", true).await;
    let path = "/v1/me/preferences";
    let (_, body) = api.act("ana", tenant, "GET", path, Value::Null).await;
    assert_eq!(body["data"]["locale"], "es");

    api.act("ana", tenant, "PATCH", path, json!({ "locale": "en" }))
        .await;
    let sounds = json!({ "sounds": { "volume": 0.25, "events": { "merge": "none" } } });
    api.act("ana", tenant, "PATCH", path, sounds).await;
    let (_, body) = api.act("ana", tenant, "GET", path, Value::Null).await;
    let data = &body["data"];
    assert_eq!(
        (&data["locale"], &data["sounds"]["volume"]),
        (&json!("en"), &json!(0.25))
    );
    assert_eq!(
        (
            &data["sounds"]["events"]["merge"],
            &data["sounds"]["events"]["task"]
        ),
        (&json!("none"), &json!("bubble"))
    );

    let (status, _) = api
        .act("ana", tenant, "PATCH", path, json!({ "theme": "rosa" }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[sqlx::test]
async fn la_foto_se_publica_y_se_quita(db: MySqlPool) {
    let api = Api::new(db).await;
    let tenant = api.tenant("mia").await;
    api.member("ana", tenant, "USER", true).await;
    let (status, _) = upload(&api, b"<svg onload=alert(1)>").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = upload(&api, &vec![0x89; 3 * 1024 * 1024]).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    let (status, body) = upload(&api, b"\x89PNG\r\n\x1a\nfoto").await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // La dirección guardada funciona sin token.
    let url = format!("/v1{}", body["data"]["avatar_url"].as_str().unwrap());
    let request = Request::get(&url).body(Body::empty()).unwrap();
    let (status, headers, bytes) = api.raw(request).await;
    assert_eq!(
        (status, bytes.as_slice()),
        (StatusCode::OK, b"\x89PNG\r\n\x1a\nfoto".as_slice())
    );
    assert_eq!(headers[header::CONTENT_TYPE], "image/png");

    let (status, _) = api
        .act("ana", tenant, "DELETE", "/v1/me/avatar", Value::Null)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = api.get(&url).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
