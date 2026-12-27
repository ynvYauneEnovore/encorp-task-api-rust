mod soporte;

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use calamine::{Reader, Xlsx};
use serde_json::{Value, json};
use soporte::Api;
use sqlx::MySqlPool;
use uuid::Uuid;

async fn download(api: &Api, who: &str, tenant: Uuid, path: &str) -> (StatusCode, String, Vec<u8>) {
    let request = Request::get(path)
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", api.keycloak.token(who)),
        )
        .header("x-tenant-id", tenant.to_string())
        .body(Body::empty())
        .unwrap();
    let (status, headers, bytes) = api.raw(request).await;
    let name = headers
        .get(header::CONTENT_DISPOSITION)
        .map(|v| v.to_str().unwrap().to_owned());
    (status, name.unwrap_or_default(), bytes)
}

async fn import(
    api: &Api,
    tenant: Uuid,
    path: &str,
    name: &str,
    bytes: &[u8],
) -> (StatusCode, Value) {
    let mut body = format!(
        "--limite\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(b"\r\n--limite--\r\n");
    let request = Request::post(path)
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", api.keycloak.token("ana")),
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
async fn resume_solo_los_proyectos_visibles(db: MySqlPool) {
    let api = Api::new(db).await;
    let tenant = api.tenant("mia").await;
    let ana = api.member("ana", tenant, "ADMIN", true).await;
    let beto = api.member("beto", tenant, "USER", true).await;
    let [web, app] = [
        api.project("ana", tenant, "WEB").await,
        api.project("ana", tenant, "APP").await,
    ];
    api.act(
        "ana",
        tenant,
        "PUT",
        &format!("/v1/projects/{app}/members/{beto}"),
        Value::Null,
    )
    .await;
    for (project, status, due) in [
        (web, "DONE", "2020-01-01"),
        (web, "TODO", "2020-01-01"),
        (app, "TODO", "2999-01-01"),
    ] {
        let body = json!({ "project_id": project, "title": "Una", "status": status, "due_date": due, "assigned_membership_id": ana });
        api.created("ana", tenant, "/v1/tasks", body).await;
    }
    sqlx::query(
        "INSERT INTO work_sessions (id, task_id, operator_membership_id, start_time, end_time)
         SELECT UUID(), id, ?, NOW() - INTERVAL 90 MINUTE, NOW() FROM tasks WHERE project_id = ? LIMIT 1",
    )
    .bind(ana.hyphenated())
    .bind(web.hyphenated())
    .execute(&api.db)
    .await
    .unwrap();

    let (status, body) = api
        .act("ana", tenant, "GET", "/v1/reports/summary", Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let data = &body["data"];
    assert_eq!(
        (&data["tasks"], &data["overdue"]),
        (&json!({ "open": 2, "done": 1 }), &json!(1))
    );
    assert_eq!(
        (&data["tracked_minutes"], &data["projects"][0]["key_code"]),
        (&json!(90), &json!("WEB"))
    );
    assert_eq!(data["people"][0]["tasks"]["open"], 2);

    let (_, body) = api
        .act("beto", tenant, "GET", "/v1/reports/summary", Value::Null)
        .await;
    assert_eq!(body["data"]["tasks"], json!({ "open": 1, "done": 0 }));
    let path = format!("/v1/reports/summary?project_id={web}");
    assert_eq!(
        api.act("beto", tenant, "GET", &path, Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    api.member("vera", tenant, "VIEWER", true).await;
    let (status, _) = api
        .act("vera", tenant, "GET", "/v1/reports/summary", Value::Null)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (_, name, bytes) =
        download(&api, "ana", tenant, "/v1/reports/summary/export?format=pdf").await;
    assert!(
        name.ends_with(".pdf\"")
            && bytes.starts_with(b"%PDF-")
            && bytes.trim_ascii_end().ends_with(b"%%EOF")
    );
    let (_, _, bytes) = download(
        &api,
        "ana",
        tenant,
        "/v1/reports/summary/export?format=xlsx&lang=en",
    )
    .await;
    let mut book: Xlsx<_> = Xlsx::new(std::io::Cursor::new(bytes)).unwrap();
    assert_eq!(
        book.sheet_names(),
        ["Summary", "By status", "By priority", "Projects", "People"]
    );
    let projects = book.worksheet_range("Projects").unwrap();
    assert_eq!(projects.get_value((1, 0)).unwrap().to_string(), "WEB · WEB");
    assert_eq!(projects.get_value((1, 5)).unwrap().to_string(), "1.5");
}

#[sqlx::test]
async fn importa_solo_las_filas_validas(db: MySqlPool) {
    let api = Api::new(db).await;
    let tenant = api.tenant("mia").await;
    let ana = api.member("ana", tenant, "ADMIN", true).await;
    let web = api.project("ana", tenant, "WEB").await;
    let (_, body) = api.act("ana", tenant, "GET", "/v1/me", Value::Null).await;
    let email = body["data"]["staff"]["email"]
        .as_str()
        .unwrap()
        .to_uppercase();
    let csv = format!(
        "Título,Asignado (email),Hito,Prioridad\nUna,{email},,alta\nDos,nadie@x.test,,\nTres,,Fase 9,\nCuatro,,,rara\n"
    );
    let path = format!("/v1/projects/{web}/tasks/import");

    let (status, body) = import(&api, tenant, &path, "a.csv", csv.as_bytes()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (
            &body["data"]["valid"],
            &body["data"]["invalid"],
            &body["data"]["created"]
        ),
        (&json!(1), &json!(3), &json!(0))
    );
    assert_eq!(
        body["data"]["rows"][0]["assigned_membership_id"],
        json!(ana)
    );

    let commit = format!("{path}?commit=true");
    let (_, body) = import(&api, tenant, &commit, "a.csv", csv.as_bytes()).await;
    assert_eq!(body["data"]["created"], 1);
    let (_, body) = api
        .act("ana", tenant, "GET", "/v1/tasks", Value::Null)
        .await;
    assert_eq!(
        (&body["meta"]["total"], &body["data"][0]["priority"]),
        (&json!(1), &json!("HIGH"))
    );

    // La plantilla que se descarga se puede volver a subir tal cual.
    let (_, _, bytes) = download(&api, "ana", tenant, "/v1/tasks/import/template").await;
    let (_, body) = import(&api, tenant, &path, "plantilla.xlsx", &bytes).await;
    assert_eq!(
        (&body["data"]["valid"], &body["data"]["invalid"]),
        (&json!(1), &json!(0)),
        "{body}"
    );
    assert_eq!(body["data"]["rows"][0]["due_date"], "2026-12-31");

    let (status, _) = import(&api, tenant, &path, "a.xlsx", b"roto").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
