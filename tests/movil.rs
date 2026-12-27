mod soporte;

use std::time::Duration;

use axum::{Json, Router, http::StatusCode, routing::post};
use serde_json::{Value, json};
use soporte::Api;
use sqlx::MySqlPool;
use tokio::{sync::mpsc, time::timeout};

const BETO: &str = "ExponentPushToken[betobetobeto]";
const CARO: &str = "ExponentPushToken[carocarocaro]";

/// Expo falso: entrega cada mensaje por el canal y da por desinstalado el teléfono de Caro.
async fn fake_expo() -> (String, mpsc::UnboundedReceiver<Value>) {
    let (sender, receiver) = mpsc::unbounded_channel();
    let router = Router::new().route(
        "/",
        post(async move |Json(messages): Json<Vec<Value>>| {
            let tickets: Vec<Value> = messages
                .iter()
                .map(|message| match message["to"] == CARO {
                    true => {
                        json!({ "status": "error", "details": { "error": "DeviceNotRegistered" } })
                    }
                    false => json!({ "status": "ok" }),
                })
                .collect();
            for message in messages {
                sender.send(message).unwrap();
            }
            Json(json!({ "data": tickets }))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (url, receiver)
}

async fn next(expo: &mut mpsc::UnboundedReceiver<Value>) -> Value {
    timeout(Duration::from_secs(5), expo.recv())
        .await
        .unwrap()
        .unwrap()
}

#[sqlx::test]
async fn avisa_a_los_telefonos_de_quien_corresponde(db: MySqlPool) {
    let (url, mut expo) = fake_expo().await;
    let api = Api::with(db, &[("EXPO_PUSH_URL", &url)]).await;
    let tenant = api.tenant("mia").await;
    api.member("ana", tenant, "ADMIN", true).await;
    let web = api.project("ana", tenant, "WEB").await;
    let beto = api.member("beto", tenant, "MANAGER", true).await;
    api.member("caro", tenant, "MANAGER", true).await;
    let link = async |who: &str, token: &str| {
        let body =
            json!({ "token": token, "platform": "android", "sounds": { "task_mine": "gota" } });
        api.act(who, tenant, "PUT", "/v1/me/devices", body).await.0
    };
    assert_eq!(link("beto", "cualquiera").await, StatusCode::BAD_REQUEST);
    assert_eq!(link("beto", BETO).await, StatusCode::NO_CONTENT);
    let create = async |assignee: Value| {
        let body = json!({ "project_id": web, "title": "Una", "assigned_membership_id": assignee });
        api.created("ana", tenant, "/v1/tasks", body).await
    };

    // A quien se le asigna le llega solo su aviso, con el sonido que eligió.
    create(json!(beto)).await;
    let message = next(&mut expo).await;
    assert_eq!(
        (&message["to"], &message["channelId"]),
        (&json!(BETO), &json!("w_task_mine_gota"))
    );
    assert!(
        message["title"]
            .as_str()
            .unwrap()
            .ends_with("te asignó WEB-1"),
        "{message}"
    );

    // El resto del equipo recibe el general. El teléfono desinstalado se olvida.
    link("caro", CARO).await;
    create(Value::Null).await;
    let messages = [next(&mut expo).await, next(&mut expo).await];
    assert!(
        messages.iter().all(|m| m["title"] == "Nueva tarea: WEB-2"),
        "{messages:?}"
    );
    let mut left = Vec::new();
    for _ in 0..50 {
        left = sqlx::query_scalar::<_, String>("SELECT token FROM mobile_push_devices")
            .fetch_all(&api.db)
            .await
            .unwrap();
        if left.len() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(left, [BETO]);

    // Nadie más puede desvincular el teléfono de Beto.
    let body = json!({ "token": BETO });
    for (who, count) in [("caro", 1), ("beto", 0)] {
        api.act(who, tenant, "POST", "/v1/me/devices/unlink", body.clone())
            .await;
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM mobile_push_devices")
            .fetch_one(&api.db)
            .await
            .unwrap();
        assert_eq!(left, count, "{who}");
    }
}

#[sqlx::test]
async fn la_actividad_respeta_los_proyectos_visibles(db: MySqlPool) {
    let api = Api::new(db).await;
    let tenant = api.tenant("mia").await;
    api.member("ana", tenant, "ADMIN", true).await;
    api.member("beto", tenant, "USER", true).await;
    let web = api.project("ana", tenant, "WEB").await;
    let task = api
        .created(
            "ana",
            tenant,
            "/v1/tasks",
            json!({ "project_id": web, "title": "Una" }),
        )
        .await;
    for status in ["TESTING", "DONE"] {
        api.act(
            "ana",
            tenant,
            "PATCH",
            &format!("/v1/tasks/{task}"),
            json!({ "status": status }),
        )
        .await;
    }
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "INSERT INTO repositories (id, project_id, full_name) VALUES (UUID(), '{web}', 'yo/panel');
         INSERT INTO github_push_events (repository_id, commit_id, repository, author, message, created_at)
         SELECT id, 'abc', full_name, 'Ana', 'fix: botón\\n\\ndetalle', '2020-01-01' FROM repositories"
    )))
    .execute(&api.db)
    .await
    .unwrap();

    let (status, body) = api
        .act("ana", tenant, "GET", "/v1/activity", Value::Null)
        .await;
    assert_eq!(
        (status, &body["meta"]["total"]),
        (StatusCode::OK, &json!(4)),
        "{body}"
    );
    let mut kinds: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        (kinds[3], &body["data"][3]["title"]),
        ("commit", &json!("fix: botón"))
    );
    kinds.sort_unstable();
    assert_eq!(kinds, ["commit", "task_created", "task_done", "task_moved"]);

    let (_, body) = api
        .act("beto", tenant, "GET", "/v1/activity", Value::Null)
        .await;
    assert_eq!(body["meta"]["total"], 0);
}
