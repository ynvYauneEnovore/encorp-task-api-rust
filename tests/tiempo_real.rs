mod soporte;

use std::{net::SocketAddr, time::Duration};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use soporte::Api;
use sqlx::MySqlPool;
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};
use uuid::Uuid;

/// Cliente mínimo de Socket.IO sobre WebSocket.
struct Client(WebSocketStream<MaybeTlsStream<TcpStream>>);

impl Client {
    async fn connect(address: SocketAddr) -> Self {
        let url = format!("ws://{address}/socket.io/?EIO=4&transport=websocket");
        let mut client = Self(connect_async(url).await.unwrap().0);
        client.next("0").await.unwrap();
        client.0.send(Message::text("40")).await.unwrap();
        client.next("40").await.unwrap();
        client
    }

    /// Siguiente mensaje con ese prefijo; `None` si no llega o se cierra la conexión.
    async fn next(&mut self, prefix: &str) -> Option<Value> {
        timeout(Duration::from_secs(2), async {
            while let Some(Ok(message)) = self.0.next().await {
                if let Ok(text) = message.to_text()
                    && let Some(rest) = text.strip_prefix(prefix)
                {
                    return Some(serde_json::from_str(rest).unwrap_or(Value::Null));
                }
            }
            None
        })
        .await
        .ok()
        .flatten()
    }

    async fn ask(&mut self, event: &str, body: Value) -> Value {
        let message = format!("421{}", json!([event, body]));
        self.0.send(Message::text(message)).await.unwrap();
        self.next("431").await.unwrap()[0].clone()
    }

    async fn event(&mut self) -> Option<Value> {
        self.next("42").await
    }
}

/// Ana administra y Beto no está asignado al proyecto de la tarea.
async fn setup(db: MySqlPool) -> (Api, SocketAddr, Uuid, Uuid) {
    let api = Api::new(db).await;
    let tenant = api.tenant("mia").await;
    api.member("ana", tenant, "ADMIN", true).await;
    let web = api.project("ana", tenant, "WEB").await;
    let body = json!({ "project_id": web, "title": "Secreta" });
    let task = api.created("ana", tenant, "/v1/tasks", body).await;
    let address = api.serve().await;
    (api, address, tenant, task)
}

#[sqlx::test]
async fn avisa_solo_a_la_organizacion_y_sin_contenido(db: MySqlPool) {
    let (api, address, tenant, task) = setup(db).await;
    let other = api.tenant("ajena").await;
    api.member("caro", other, "ADMIN", true).await;
    let mut ana = Client::connect(address).await;
    let mut caro = Client::connect(address).await;
    let mut nobody = Client::connect(address).await;
    assert_eq!(
        nobody.ask("subscribe", json!({ "token": "x" })).await["subscribed"],
        false
    );
    for (client, who) in [(&mut ana, "ana"), (&mut caro, "caro")] {
        let reply = client
            .ask("subscribe", json!({ "token": api.keycloak.token(who) }))
            .await;
        assert_eq!(reply["subscribed"], true, "{reply}");
    }

    let path = format!("/v1/tasks/{task}");
    api.act("ana", tenant, "PATCH", &path, json!({ "status": "DONE" }))
        .await;
    let event = ana.event().await.unwrap();
    assert_eq!(event[0], "task_updated");
    assert_eq!(
        (&event[1]["task_id"], &event[1]["changes"]),
        (&json!(task), &json!(["status"]))
    );
    assert!(!event.to_string().contains("Secreta"));
    let (caro, nobody) = tokio::join!(caro.event(), nobody.event());
    assert_eq!((caro, nobody), (None, None));
}

#[sqlx::test]
async fn la_presencia_respeta_quien_puede_ver_la_tarea(db: MySqlPool) {
    let (api, address, tenant, task) = setup(db).await;
    api.member("beto", tenant, "USER", true).await;
    api.member("mario", tenant, "MANAGER", true).await;
    let mut clients = Vec::new();
    for (who, visible) in [("ana", true), ("beto", false), ("mario", true)] {
        let mut client = Client::connect(address).await;
        client
            .ask("subscribe", json!({ "token": api.keycloak.token(who) }))
            .await;
        let reply = client.ask("task_watch", json!({ "task_id": task })).await;
        assert_eq!(reply["watching"], visible, "{who}");
        clients.push(client);
    }
    let mut ana = clients.remove(0);
    let count = |event: Option<Value>| event.unwrap()[1]["viewers"].as_array().unwrap().len();
    assert_eq!(count(ana.event().await), 1);
    assert_eq!(count(ana.event().await), 2);
    drop(clients);
    assert_eq!(count(ana.event().await), 1);
}

#[sqlx::test]
async fn quitar_a_alguien_corta_su_conexion(db: MySqlPool) {
    let (api, address, tenant, _) = setup(db).await;
    let beto = api.member("beto", tenant, "MANAGER", true).await;
    let mut client = Client::connect(address).await;
    client
        .ask("subscribe", json!({ "token": api.keycloak.token("beto") }))
        .await;
    api.act(
        "ana",
        tenant,
        "DELETE",
        &format!("/v1/members/{beto}"),
        Value::Null,
    )
    .await;
    // 41 es la despedida de Socket.IO.
    assert!(client.next("41").await.is_some());
}
