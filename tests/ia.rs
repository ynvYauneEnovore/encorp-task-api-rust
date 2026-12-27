mod soporte;

use std::time::Duration;

use aws_lc_rs::hmac;
use axum::{
    Json, Router,
    body::Body,
    http::{Request, StatusCode},
    routing::post,
};
use serde_json::{Value, json};
use soporte::Api;
use sqlx::MySqlPool;
use uuid::Uuid;

/// Gemini falso: explica los commits, salvo los que dicen "raro".
async fn fake_gemini() -> String {
    let router = Router::new().route(
        "/v1beta/models/{call}",
        post(async |Json(body): Json<Value>| {
            let input = body["contents"][0]["parts"][0]["text"].as_str().unwrap();
            let text = if input.contains("raro") {
                "no sé".into()
            } else {
                json!({ "summary": "Se arregló el botón.", "title": "Arreglar el botón", "es": "Ya funciona.", "en": "It works now." })
                    .to_string()
            };
            Json(json!({
                "candidates": [{ "content": { "parts": [{ "text": text }] } }],
                "usageMetadata": { "promptTokenCount": 120, "candidatesTokenCount": 30 },
            }))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}

async fn push(api: &Api, commits: Value) {
    let body = json!({ "repository": { "full_name": "yo/panel" }, "commits": commits }).to_string();
    let key = hmac::Key::new(hmac::HMAC_SHA256, b"secreto");
    let signature: String = hmac::sign(&key, body.as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let request = Request::post("/webhooks/github")
        .header("x-github-event", "push")
        .header("x-hub-signature-256", format!("sha256={signature}"))
        .body(Body::from(body))
        .unwrap();
    assert_eq!(api.raw(request).await.0, StatusCode::OK);
}

/// Espera a que se registren `count` consultas a la IA.
async fn calls(api: &Api, tenant: Uuid, count: usize) -> Value {
    for _ in 0..50 {
        let (status, body) = api
            .act("ana", tenant, "GET", "/v1/ai/calls", Value::Null)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if body["meta"]["total"] == count {
            return body["data"].clone();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("no llegaron {count} consultas");
}

#[sqlx::test]
async fn explica_los_commits_y_registra_cada_consulta(db: MySqlPool) {
    let url = fake_gemini().await;
    let env = [
        ("GEMINI_API_URL", url.as_str()),
        ("GEMINI_API_KEY", "clave"),
        ("GITHUB_WEBHOOK_SECRET", "secreto"),
    ];
    let api = Api::with(db, &env).await;
    let tenant = api.tenant("mia").await;
    api.member("ana", tenant, "ADMIN", true).await;
    let web = api.project("ana", tenant, "WEB").await;
    sqlx::query(
        "INSERT INTO repositories (id, project_id, full_name) VALUES (UUID(), ?, 'yo/panel')",
    )
    .bind(web.hyphenated())
    .execute(&api.db)
    .await
    .unwrap();

    push(
        &api,
        json!([
            { "id": "a".repeat(40), "message": "fix: botón" },
            { "id": "b".repeat(40), "message": "raro" },
        ]),
    )
    .await;
    let logs = calls(&api, tenant, 2).await;
    let failed = logs
        .as_array()
        .unwrap()
        .iter()
        .find(|log| log["status"] == "error")
        .unwrap();
    let path = format!("/v1/ai/calls/{}", failed["id"].as_str().unwrap());
    let (_, body) = api.act("ana", tenant, "GET", &path, Value::Null).await;
    assert_eq!(body["data"]["output"], "no sé");
    let (_, body) = api
        .act("ana", tenant, "GET", "/v1/ai/usage", Value::Null)
        .await;
    assert_eq!(
        (&body["data"][0]["calls"], &body["data"][0]["prompt_tokens"]),
        (&json!(2), &json!(240))
    );

    let (_, body) = api
        .act("ana", tenant, "GET", "/v1/tasks", Value::Null)
        .await;
    let tasks = body["data"].as_array().unwrap();
    let explained = tasks
        .iter()
        .find(|task| task["title"] == "Arreglar el botón")
        .unwrap();
    let path = format!("/v1/tasks/{}", explained["id"].as_str().unwrap());
    let (_, body) = api.act("ana", tenant, "GET", &path, Value::Null).await;
    let description = body["data"]["description"].as_str().unwrap();
    assert!(
        description.starts_with("## Qué cambió\n\nYa funciona."),
        "{description}"
    );
    assert!(description.contains("## Mensaje original"));
    assert!(tasks.iter().any(|task| task["title"] == "raro"));
    let (_, body) = api
        .act("ana", tenant, "GET", "/v1/commits", Value::Null)
        .await;
    assert!(
        body["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["summary"] == "Se arregló el botón.")
    );

    // El registro es de la organización y solo lo ve la administración.
    api.member("beto", tenant, "MANAGER", true).await;
    let (status, _) = api
        .act("beto", tenant, "GET", "/v1/ai/calls", Value::Null)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let other = api.tenant("otra").await;
    api.member("caro", other, "ADMIN", true).await;
    let (_, body) = api
        .act("caro", other, "GET", "/v1/ai/calls", Value::Null)
        .await;
    assert_eq!(body["meta"]["total"], 0);
}
