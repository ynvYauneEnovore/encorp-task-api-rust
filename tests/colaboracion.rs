mod soporte;

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use serde_json::{Value, json};
use soporte::Api;
use sqlx::MySqlPool;
use uuid::Uuid;

/// Ana administra, Beto colabora en WEB y Vera solo mira. Devuelve una tarea.
async fn setup(db: MySqlPool) -> (Api, Uuid, Uuid) {
    let api = Api::new(db).await;
    let tenant = api.tenant("mia").await;
    api.member("ana", tenant, "ADMIN", true).await;
    let web = api.project("ana", tenant, "WEB").await;
    for (who, role) in [("beto", "USER"), ("caro", "USER"), ("vera", "VIEWER")] {
        let member = api.member(who, tenant, role, true).await;
        let path = format!("/v1/projects/{web}/members/{member}");
        api.act("ana", tenant, "PUT", &path, Value::Null).await;
    }
    let body = json!({ "project_id": web, "title": "Tarea" });
    let task = api.created("ana", tenant, "/v1/tasks", body).await;
    (api, tenant, task)
}

async fn upload(
    api: &Api,
    who: &str,
    tenant: Uuid,
    task: Uuid,
    bytes: &[u8],
) -> (StatusCode, Value) {
    let mut body = b"--limite\r\nContent-Disposition: form-data; name=\"file\"; filename=\"../a\xc3\xb1o.pdf\"\r\nContent-Type: application/pdf\r\n\r\n".to_vec();
    body.extend_from_slice(bytes);
    body.extend_from_slice(b"\r\n--limite--\r\n");
    let request = Request::post(format!("/v1/tasks/{task}/attachments"))
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", api.keycloak.token(who)),
        )
        .header("x-tenant-id", tenant.to_string())
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=limite")
        .body(Body::from(body))
        .unwrap();
    let (status, _, bytes) = api.raw(request).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[sqlx::test]
async fn cada_quien_borra_lo_suyo_y_el_administrador_todo(db: MySqlPool) {
    let (api, tenant, task) = setup(db).await;
    let list = format!("/v1/tasks/{task}/comments");
    let body = json!({ "content": " Hola " });
    let (status, _) = api.act("vera", tenant, "POST", &list, body.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let first = api.created("beto", tenant, &list, body.clone()).await;
    let second = api.created("beto", tenant, &list, body).await;

    let (_, body) = api.act("vera", tenant, "GET", &list, Value::Null).await;
    assert_eq!(
        (&body["meta"]["total"], &body["data"][0]["content"]),
        (&json!(2), &json!("Hola"))
    );
    for (who, id, expected) in [
        ("caro", first, StatusCode::FORBIDDEN),
        ("beto", first, StatusCode::NO_CONTENT),
        ("ana", second, StatusCode::NO_CONTENT),
        ("ana", second, StatusCode::NOT_FOUND),
    ] {
        let (status, _) = api
            .act(who, tenant, "DELETE", &format!("{list}/{id}"), Value::Null)
            .await;
        assert_eq!(status, expected, "{who}");
    }
}

#[sqlx::test]
async fn solo_una_sesion_en_marcha_por_persona(db: MySqlPool) {
    let (api, tenant, task) = setup(db).await;
    let other = api.tenant("otra").await;
    let staff: String = sqlx::query_scalar("SELECT CAST(staff_id AS CHAR) FROM memberships m JOIN staff s ON s.id = m.staff_id WHERE s.email = 'beto@test.dev'")
        .fetch_one(&api.db).await.unwrap();
    sqlx::query(
        "INSERT INTO memberships (staff_id, tenant_id, role, is_active) VALUES (?, ?, 'ADMIN', 1)",
    )
    .bind(staff)
    .bind(other.hyphenated())
    .execute(&api.db)
    .await
    .unwrap();
    let project = api.project("beto", other, "OTR").await;
    let other_task = api
        .created(
            "beto",
            other,
            "/v1/tasks",
            json!({ "project_id": project, "title": "Otra" }),
        )
        .await;

    let sessions = format!("/v1/tasks/{task}/work-sessions");
    api.created("beto", tenant, &sessions, Value::Null).await;
    api.created(
        "beto",
        other,
        &format!("/v1/tasks/{other_task}/work-sessions"),
        Value::Null,
    )
    .await;
    let (_, body) = api
        .act("beto", tenant, "GET", "/v1/me/work-session", Value::Null)
        .await;
    assert_eq!(body["data"]["task_reference"], "OTR-1");
    let (_, body) = api.act("ana", tenant, "GET", &sessions, Value::Null).await;
    assert!(body["data"]["items"][0]["end_time"].is_string(), "{body}");
    for expected in [StatusCode::NO_CONTENT, StatusCode::NOT_FOUND] {
        let (status, _) = api
            .act("beto", tenant, "DELETE", "/v1/me/work-session", Value::Null)
            .await;
        assert_eq!(status, expected);
    }
}

#[sqlx::test]
async fn adjunta_descarga_y_elimina_archivos(db: MySqlPool) {
    let (api, tenant, task) = setup(db).await;
    let (status, body) = upload(&api, "beto", tenant, task, b"%PDF-prueba").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["file_name"], "año.pdf");
    let path = format!(
        "/v1/tasks/{task}/attachments/{}",
        body["data"]["id"].as_str().unwrap()
    );

    let request = Request::get(format!("{path}?inline=true"))
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", api.keycloak.token("vera")),
        )
        .header("x-tenant-id", tenant.to_string())
        .body(Body::empty())
        .unwrap();
    let (status, headers, bytes) = api.raw(request).await;
    assert_eq!(
        (status, bytes.as_slice()),
        (StatusCode::OK, b"%PDF-prueba".as_slice())
    );
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert!(
        headers[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .starts_with("inline;")
    );

    let (status, _) = api.act("caro", tenant, "DELETE", &path, Value::Null).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = api.act("beto", tenant, "DELETE", &path, Value::Null).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[sqlx::test]
async fn rechaza_archivos_vacios_o_enormes(db: MySqlPool) {
    let (api, tenant, task) = setup(db).await;
    let (status, _) = upload(&api, "beto", tenant, task, b"").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    for size in [10 * 1024 * 1024 + 1, 11 * 1024 * 1024] {
        let (status, body) = upload(&api, "beto", tenant, task, &vec![7; size]).await;
        assert_eq!(
            (status, &body["code"]),
            (StatusCode::PAYLOAD_TOO_LARGE, &json!("file_too_large"))
        );
    }
    let (status, _) = upload(&api, "beto", tenant, task, &vec![7; 10 * 1024 * 1024]).await;
    assert_eq!(status, StatusCode::CREATED);
}
