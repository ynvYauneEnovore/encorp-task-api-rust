mod soporte;

use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use soporte::Api;
use sqlx::MySqlPool;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::mpsc,
    time::timeout,
};
use uuid::Uuid;

/// Servidor SMTP mínimo: entrega cada correo recibido por el canal.
async fn mailbox() -> (String, mpsc::UnboundedReceiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let (sender, receiver) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let sender = sender.clone();
            tokio::spawn(async move {
                let (reader, mut writer) = stream.into_split();
                let mut lines = BufReader::new(reader).lines();
                writer.write_all(b"220 listo\r\n").await.unwrap();
                let mut body: Option<String> = None;
                while let Ok(Some(line)) = lines.next_line().await {
                    let reply = match (&mut body, line.as_str()) {
                        (Some(text), ".") => {
                            sender.send(std::mem::take(text)).unwrap();
                            body = None;
                            "250 recibido\r\n"
                        }
                        (Some(text), line) => {
                            text.push_str(line);
                            text.push('\n');
                            continue;
                        }
                        (None, "DATA") => {
                            body = Some(String::new());
                            "354 adelante\r\n"
                        }
                        (None, _) => "250 ok\r\n",
                    };
                    writer.write_all(reply.as_bytes()).await.unwrap();
                }
            });
        }
    });
    (port, receiver)
}

/// Ana administra, Beto y Caro colaboran en WEB y Dani no está en el proyecto.
async fn setup(api: &Api) -> (Uuid, Uuid, [Uuid; 3]) {
    let tenant = api.tenant("mia").await;
    api.member("ana", tenant, "ADMIN", true).await;
    let web = api.project("ana", tenant, "WEB").await;
    let mut members = [Uuid::nil(); 3];
    for (slot, who) in members.iter_mut().zip(["beto", "caro", "dani"]) {
        *slot = api.member(who, tenant, "USER", true).await;
    }
    for member in &members[..2] {
        let path = format!("/v1/projects/{web}/members/{member}");
        api.act("ana", tenant, "PUT", &path, Value::Null).await;
    }
    (tenant, web, members)
}

async fn kinds(api: &Api, who: &str, tenant: Uuid) -> Vec<String> {
    let (_, body) = api
        .act(who, tenant, "GET", "/v1/me/notifications", Value::Null)
        .await;
    let mut kinds: Vec<String> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["type"].as_str().unwrap().to_owned())
        .collect();
    kinds.sort();
    kinds
}

#[sqlx::test]
async fn avisa_a_quien_corresponde(db: MySqlPool) {
    let api = Api::new(db).await;
    let (tenant, web, [beto, caro, dani]) = setup(&api).await;
    let body = json!({ "project_id": web, "title": "Tarea", "assigned_membership_id": beto });
    let task = api.created("ana", tenant, "/v1/tasks", body).await;
    let path = format!("/v1/tasks/{task}");
    // Lo que hace la propia persona no le genera avisos.
    api.act("beto", tenant, "PATCH", &path, json!({ "status": "TODO" }))
        .await;
    api.act("ana", tenant, "PATCH", &path, json!({ "status": "DONE" }))
        .await;
    let comment = json!({ "content": "Miren", "mentions": [caro, dani] });
    api.act("ana", tenant, "POST", &format!("{path}/comments"), comment)
        .await;

    assert_eq!(
        kinds(&api, "beto", tenant).await,
        ["ASSIGNED", "COMMENT", "STATUS_CHANGED"]
    );
    assert_eq!(kinds(&api, "caro", tenant).await, ["MENTION"]);
    // Dani no puede ver la tarea: mencionarle no le revela nada.
    assert!(kinds(&api, "dani", tenant).await.is_empty());
    assert!(kinds(&api, "ana", tenant).await.is_empty());
}

#[sqlx::test]
async fn cuenta_y_marca_solo_los_avisos_propios(db: MySqlPool) {
    let api = Api::new(db).await;
    let (tenant, web, [beto, ..]) = setup(&api).await;
    for title in ["Una", "Dos"] {
        let body = json!({ "project_id": web, "title": title, "assigned_membership_id": beto });
        api.created("ana", tenant, "/v1/tasks", body).await;
    }
    let summary = async || {
        let path = "/v1/me/notifications/summary";
        let (_, body) = api.act("beto", tenant, "GET", path, Value::Null).await;
        (
            body["data"]["unread"].as_i64().unwrap(),
            body["data"]["unseen"].as_i64().unwrap(),
        )
    };
    assert_eq!(summary().await, (2, 2));
    api.act(
        "beto",
        tenant,
        "PUT",
        "/v1/me/notifications/seen/inbox",
        Value::Null,
    )
    .await;
    assert_eq!(summary().await, (2, 0));

    let (_, body) = api
        .act(
            "beto",
            tenant,
            "GET",
            "/v1/me/notifications?limit=1",
            Value::Null,
        )
        .await;
    let read = format!(
        "/v1/me/notifications/{}/read",
        body["data"][0]["id"].as_str().unwrap()
    );
    let (status, _) = api.act("ana", tenant, "PUT", &read, Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    for _ in 0..2 {
        let (status, _) = api.act("beto", tenant, "PUT", &read, Value::Null).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    assert_eq!(summary().await.0, 1);
    api.act(
        "beto",
        tenant,
        "PUT",
        "/v1/me/notifications/read",
        Value::Null,
    )
    .await;
    assert_eq!(summary().await.0, 0);
    let (status, _) = api
        .act(
            "beto",
            tenant,
            "PUT",
            "/v1/me/notifications/seen/otra",
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[sqlx::test]
async fn el_correo_respeta_las_preferencias(db: MySqlPool) {
    let (port, mut inbox) = mailbox().await;
    let env = [
        ("SMTP_HOST", "127.0.0.1"),
        ("SMTP_PORT", port.as_str()),
        ("SMTP_FROM", "WORKER <no-reply@test.dev>"),
    ];
    let api = Api::with(db, &env).await;
    let (tenant, web, [beto, caro, _]) = setup(&api).await;
    let silence = json!({ "email_notifications": false });
    api.act("caro", tenant, "PATCH", "/v1/me/preferences", silence)
        .await;
    for member in [caro, beto] {
        let body = json!({ "project_id": web, "title": "Tarea", "assigned_membership_id": member });
        api.created("ana", tenant, "/v1/tasks", body).await;
    }
    let email = timeout(Duration::from_secs(5), inbox.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(email.contains("To: beto@test.dev"), "{email}");
    assert!(
        timeout(Duration::from_millis(500), inbox.recv())
            .await
            .is_err()
    );
}
