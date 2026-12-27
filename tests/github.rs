mod soporte;

use std::{collections::HashMap, time::Duration};

use aws_lc_rs::hmac;
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, Query},
    http::{Request, StatusCode},
    routing::get,
};
use serde_json::{Value, json};
use soporte::Api;
use sqlx::MySqlPool;
use uuid::Uuid;

const SECRET: &str = "secreto";

/// GitHub falso: `yo/panel` tiene 101 commits y el resto no existe.
async fn fake_github() -> String {
    let router = Router::new()
        .route(
            "/user/repos",
            get(async || Json(json!([{ "full_name": "Yo/Panel", "private": true }]))),
        )
        .route(
            "/repos/{owner}/{name}/commits",
            get(async |Path((_, name)): Path<(String, String)>, Query(query): Query<HashMap<String, String>>| {
                if name != "panel" {
                    return (StatusCode::NOT_FOUND, Json(json!({})));
                }
                let range = if query["page"] == "1" { 0..100 } else { 100..101 };
                let commits: Vec<Value> = range
                    .map(|n| json!({ "sha": format!("{n:040}"), "commit": { "message": "x", "author": { "name": "Ana", "date": "2024-01-01T00:00:00Z" } } }))
                    .collect();
                (StatusCode::OK, Json(json!(commits)))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}

/// Ana administra la organización y la plataforma; el proyecto WEB tiene `yo/panel`.
async fn setup(db: MySqlPool) -> (Api, String, Uuid, Uuid) {
    let url = fake_github().await;
    let env = [
        ("GITHUB_API_URL", url.as_str()),
        ("GITHUB_PAT", "x"),
        ("GITHUB_WEBHOOK_SECRET", SECRET),
    ];
    let api = Api::with(db, &env).await;
    let tenant = api.tenant("mia").await;
    api.member("ana", tenant, "ADMIN", true).await;
    let web = api.project("ana", tenant, "WEB").await;
    let mut claims = api.keycloak.claims("ana");
    claims["realm_access"] = json!({ "roles": ["ADMIN"] });
    let root = api.keycloak.sign(&claims);
    let path = format!("/v1/projects/{web}/repositories");
    let body = json!({ "full_names": ["yo/panel", "yo/otro"] });
    let (status, body) = api
        .send("POST", &path, Some(&root), Some(tenant), Some(body))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    (api, root, tenant, web)
}

async fn deliver(api: &Api, event: &str, body: &Value, secret: &str) -> (StatusCode, Value) {
    let body = body.to_string();
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    let signature: String = hmac::sign(&key, body.as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let request = Request::post("/webhooks/github")
        .header("x-github-event", event)
        .header("x-hub-signature-256", format!("sha256={signature}"))
        .body(Body::from(body))
        .unwrap();
    let (status, _, bytes) = api.raw(request).await;
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn push(commits: Value) -> Value {
    json!({ "ref": "refs/heads/main", "repository": { "full_name": "yo/panel" }, "commits": commits })
}

async fn tasks(api: &Api, tenant: Uuid) -> Value {
    api.act("ana", tenant, "GET", "/v1/tasks", Value::Null)
        .await
        .1
}

#[sqlx::test]
async fn un_commit_crea_su_tarea_una_sola_vez(db: MySqlPool) {
    let (api, _, tenant, web) = setup(db).await;
    let event = push(json!([
        { "id": "a".repeat(40), "message": "fix: botón", "author": { "name": "Ana" }, "added": ["a.rs"] },
        { "id": "b".repeat(40), "message": "Merge branch 'x'", "author": { "name": "Ana" } },
        { "id": "c".repeat(40), "message": "feat: repetido", "distinct": false },
    ]));
    let (status, _) = deliver(&api, "push", &event, "otro").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    for _ in 0..2 {
        let (status, body) = deliver(&api, "push", &event, SECRET).await;
        assert_eq!((status, &body["processed"]), (StatusCode::OK, &json!(true)));
    }
    let body = tasks(&api, tenant).await;
    assert_eq!(
        (&body["meta"]["total"], &body["data"][0]["title"]),
        (&json!(1), &json!("fix: botón"))
    );
    assert_eq!(body["data"][0]["labels"], json!(["commit", "fix", "panel"]));
    let path = format!(
        "/v1/tasks/{}/commits",
        body["data"][0]["id"].as_str().unwrap()
    );
    let (_, body) = api.act("ana", tenant, "GET", &path, Value::Null).await;
    assert_eq!(body["data"][0]["author"], "Ana");

    // Con la opción apagada, el commit se registra sin crear tarea.
    let list = format!("/v1/projects/{web}/repositories");
    let (_, body) = api.act("ana", tenant, "GET", &list, Value::Null).await;
    let id = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["full_name"] == "yo/panel")
        .unwrap()["id"]
        .clone();
    let path = format!("/v1/repositories/{}", id.as_str().unwrap());
    api.act(
        "ana",
        tenant,
        "PATCH",
        &path,
        json!({ "creates_tasks": false }),
    )
    .await;
    deliver(
        &api,
        "push",
        &push(json!([{ "id": "d".repeat(40), "message": "feat: otro" }])),
        SECRET,
    )
    .await;
    assert_eq!(tasks(&api, tenant).await["meta"]["total"], 1);
}

#[sqlx::test]
async fn un_commit_cierra_la_tarea_que_cita(db: MySqlPool) {
    let (api, _, tenant, web) = setup(db).await;
    let beto = api.member("beto", tenant, "MANAGER", true).await;
    for title in ["Una", "Dos"] {
        let body = json!({ "project_id": web, "title": title, "assigned_membership_id": beto });
        api.created("ana", tenant, "/v1/tasks", body).await;
    }
    let commit = json!([{ "id": "e".repeat(40), "message": "Cierra WEB-1, ver WEB-2", "author": { "name": "Ana" } }]);
    deliver(&api, "push", &push(commit), SECRET).await;

    let body = tasks(&api, tenant).await;
    assert_eq!(body["meta"]["total"], 2);
    assert_eq!(
        (&body["data"][0]["status"], &body["data"][1]["status"]),
        (&json!("BACKLOG"), &json!("DONE"))
    );
    let (_, body) = api
        .act("beto", tenant, "GET", "/v1/me/notifications", Value::Null)
        .await;
    assert_eq!(body["data"][0]["type"], "CLOSED_BY_COMMIT");
}

#[sqlx::test]
async fn importa_el_historial_sin_repetir(db: MySqlPool) {
    let (api, root, tenant, web) = setup(db).await;
    let total = async |expected: i64| {
        for _ in 0..50 {
            let (_, body) = api
                .act("ana", tenant, "GET", "/v1/commits?limit=1", Value::Null)
                .await;
            if body["meta"]["total"] == expected {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        false
    };
    assert!(total(101).await);
    let sync = format!("/v1/projects/{web}/repositories/sync");
    let (status, _) = api.act("ana", tenant, "POST", &sync, Value::Null).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(total(101).await);
    // Importar historial viejo no llena el tablero de tareas.
    assert_eq!(tasks(&api, tenant).await["meta"]["total"], 0);

    let (_, body) = api
        .call("GET", "/v1/github/repositories", Some(&root), None)
        .await;
    assert_eq!(body["data"][0]["linked_project_id"], json!(web));
}

#[sqlx::test]
async fn el_token_comun_es_solo_de_la_plataforma(db: MySqlPool) {
    let (api, _, tenant, web) = setup(db).await;
    let (status, _) = api
        .act("ana", tenant, "GET", "/v1/github/repositories", Value::Null)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let path = format!("/v1/projects/{web}/repositories");
    let body = json!({ "full_names": ["ajeno/privado"] });
    let (status, _) = api.act("ana", tenant, "POST", &path, body).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Quien no está en el proyecto no ve sus commits.
    api.member("beto", tenant, "USER", true).await;
    let (_, body) = api
        .act("beto", tenant, "GET", "/v1/commits", Value::Null)
        .await;
    assert_eq!(body["meta"]["total"], 0);
}
