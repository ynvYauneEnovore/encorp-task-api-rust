mod soporte;

use std::time::Duration;

use axum::{
    Json, Router,
    body::Body,
    http::{Request, StatusCode, header},
    routing::post,
};
use serde_json::{Value, json};
use soporte::{Api, correo::mailbox};
use sqlx::MySqlPool;
use tokio::{
    sync::mpsc::UnboundedReceiver,
    time::{sleep, timeout},
};
use uuid::Uuid;

const NOTHING: Value = Value::Null;

/// API cuyo sitio es de la organización `mia`: Ana administra, Beto modera y Caro solo colabora.
async fn site(db: MySqlPool, env: &[(&str, &str)]) -> (Api, Uuid) {
    let tenant = Uuid::now_v7();
    let id = tenant.to_string();
    let env = [env, &[("WEB_TENANT_ID", id.as_str())]].concat();
    let api = Api::with(db, &env).await;
    sqlx::query("INSERT INTO tenants (id, name, subdomain) VALUES (?, 'mia', 'mia')")
        .bind(tenant.hyphenated())
        .execute(&api.db)
        .await
        .unwrap();
    api.member("ana", tenant, "ADMIN", true).await;
    let beto = api.member("beto", tenant, "USER", true).await;
    api.member("caro", tenant, "USER", true).await;
    sqlx::query(
        "INSERT INTO membership_permissions (membership_id, permission) VALUES (?, 'web:moderate')",
    )
    .bind(beto.hyphenated())
    .execute(&api.db)
    .await
    .unwrap();
    (api, tenant)
}

/// Envía un formulario público desde una dirección.
async fn send(api: &Api, ip: &str, path: &str, body: &Value) -> StatusCode {
    let request = Request::post(path)
        .header("x-forwarded-for", ip)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    api.raw(request).await.0
}

/// Avisos del sitio de una persona, esperando a que llegue `count`: se registran en segundo plano.
async fn notices(api: &Api, who: &str, tenant: Uuid, count: usize) -> Vec<Value> {
    for _ in 0..100 {
        let (_, body) = api
            .act(who, tenant, "GET", "/v1/me/notifications", NOTHING)
            .await;
        let list = body["data"].as_array().unwrap().clone();
        if list.len() >= count {
            return list;
        }
        sleep(Duration::from_millis(50)).await;
    }
    panic!("{who} no recibió {count} avisos");
}

async fn next(mail: &mut UnboundedReceiver<String>) -> String {
    timeout(Duration::from_secs(5), mail.recv())
        .await
        .unwrap()
        .unwrap()
}

#[sqlx::test]
async fn modera_y_responde_comentarios(db: MySqlPool) {
    let (api, tenant) = site(db, &[("WEB_IP_SALT", "sal")]).await;
    let author = api
        .created(
            "ana",
            tenant,
            "/v1/web/authors",
            json!({ "name": "Ana", "slug": "ana" }),
        )
        .await;
    let article = |slug: &str, status: &str, open: bool| {
        json!({ "author_id": author, "status": status, "comments_open": open,
                "translations": [{ "locale": "es", "slug": slug, "title": slug }] })
    };
    let post = api
        .created(
            "ana",
            tenant,
            "/v1/web/posts",
            article("abierto", "published", true),
        )
        .await;
    let closed = api
        .created(
            "ana",
            tenant,
            "/v1/web/posts",
            article("cerrado", "published", false),
        )
        .await;
    let draft = api
        .created(
            "ana",
            tenant,
            "/v1/web/posts",
            article("borrador", "draft", true),
        )
        .await;
    let path = format!("/v1/site/posts/{post}/comments");
    let body =
        json!({ "name": " Zoe ", "email": "zoe@example.com", "content": "¡Bien!", "locale": "es" });

    assert_eq!(
        send(&api, "1.1.1.1", &path, &body).await,
        StatusCode::ACCEPTED
    );
    let mut robot = body.clone();
    robot["website"] = json!("http://spam.test");
    assert_eq!(
        send(&api, "1.1.1.1", &path, &robot).await,
        StatusCode::ACCEPTED
    );
    let mut bad = body.clone();
    bad["email"] = json!("zoe@casa");
    assert_eq!(
        send(&api, "1.1.1.1", &path, &bad).await,
        StatusCode::BAD_REQUEST
    );
    for (post, expected) in [
        (closed, StatusCode::BAD_REQUEST),
        (draft, StatusCode::NOT_FOUND),
    ] {
        let path = format!("/v1/site/posts/{post}/comments");
        assert_eq!(send(&api, "1.1.1.1", &path, &body).await, expected);
    }
    assert_eq!(
        send(&api, "1.1.1.1", &path, &body).await,
        StatusCode::TOO_MANY_REQUESTS
    );
    let stored: String = sqlx::query_scalar("SELECT ip_hash FROM web_comments")
        .fetch_one(&api.db)
        .await
        .unwrap();
    assert!(stored.len() == 64 && !stored.contains("1.1.1.1"));

    // Pendiente: no se ve en el sitio y avisa a quien modera, no a todo el equipo.
    assert_eq!(api.get(&path).await.1["data"], json!([]));
    for who in ["ana", "beto"] {
        let list = notices(&api, who, tenant, 1).await;
        assert_eq!(
            (&list[0]["type"], &list[0]["actor_name"]),
            (&json!("WEB_COMMENT"), &json!("Zoe"))
        );
        assert_eq!(list[0]["tenant_id"], json!(tenant));
    }
    let (_, body) = api
        .act("caro", tenant, "GET", "/v1/me/notifications", NOTHING)
        .await;
    assert_eq!(body["data"], json!([]));
    assert_eq!(
        api.act("caro", tenant, "GET", "/v1/web/comments", NOTHING)
            .await
            .0,
        StatusCode::FORBIDDEN
    );

    let (_, body) = api
        .act(
            "beto",
            tenant,
            "GET",
            "/v1/web/comments?status=pending",
            NOTHING,
        )
        .await;
    assert_eq!(
        (&body["meta"]["total"], &body["data"][0]["post_title"]),
        (&json!(1), &json!("abierto"))
    );
    let id = body["data"][0]["id"].as_str().unwrap().to_owned();
    let reply = format!("/v1/web/comments/{id}/reply");
    let (status, _) = api
        .act(
            "beto",
            tenant,
            "POST",
            &reply,
            json!({ "content": "¡Gracias!" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let (_, public) = api.get(&path).await;
    let list = public["data"].as_array().unwrap();
    assert_eq!(
        (list.len(), &list[0]["name"], &list[1]["parent_id"]),
        (2, &json!("Zoe"), &json!(id))
    );
    assert!(list[1]["is_staff_reply"] == true && list[0].get("email").is_none());

    // El comentario y su respuesta son dos; el enlace del aviso abre solo uno.
    let only = format!("/v1/web/comments?id={id}");
    let (_, body) = api.act("beto", tenant, "GET", &only, NOTHING).await;
    assert_eq!(
        (&body["meta"]["total"], &body["data"][0]["id"]),
        (&json!(1), &json!(id))
    );

    let moderate = format!("/v1/web/comments/{id}");
    let other = api.tenant("otra").await;
    api.member("omar", other, "ADMIN", true).await;
    let spam = json!({ "status": "spam" });
    assert_eq!(
        api.act("omar", other, "PATCH", &moderate, spam.clone())
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        api.act("beto", tenant, "PATCH", &moderate, spam).await.0,
        StatusCode::NO_CONTENT
    );
    let (status, _) = api
        .act("beto", tenant, "POST", &reply, json!({ "content": "No" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[sqlx::test]
async fn recibe_agradece_y_responde_mensajes(db: MySqlPool) {
    let (port, mut mail) = mailbox().await;
    let env = [
        ("SMTP_HOST", "127.0.0.1"),
        ("SMTP_PORT", port.as_str()),
        ("SMTP_FROM", "WORKER <no-reply@example.com>"),
        ("WEB_REPLY_FROM", "Equipo <hola@example.com>"),
        ("WEB_NOTIFY_EMAIL", "equipo@example.com"),
        ("WEB_BRAND_NAME", "Luz"),
    ];
    let (api, tenant) = site(db, &env).await;
    let path = "/v1/site/messages";
    let body = json!({ "name": "Zoe", "email": "Zoe@example.com", "service": "Web", "message": "Hola <b>",
                       "locale": "en", "consent": true });
    let mut refused = body.clone();
    refused["consent"] = json!(false);
    assert_eq!(
        send(&api, "1.1.1.1", path, &refused).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        send(&api, "1.1.1.1", path, &body).await,
        StatusCode::ACCEPTED
    );
    let (first, second) = (next(&mut mail).await, next(&mut mail).await);
    let (thanks, notice) = if first.contains("To: Zoe@") {
        (first, second)
    } else {
        (second, first)
    };
    assert!(
        thanks.contains("From: Equipo <hola@example.com>")
            && thanks.contains("Auto-Submitted: auto-replied")
    );
    assert!(
        thanks.contains("Dear Zoe:") && thanks.contains("Thank you for trusting Luz"),
        "{thanks}"
    );
    assert!(notice.contains("To: equipo@example.com"));
    notices(&api, "ana", tenant, 1).await;

    // La misma dirección no recibe otro agradecimiento, solo el equipo su aviso.
    assert_eq!(
        send(&api, "2.2.2.2", path, &body).await,
        StatusCode::ACCEPTED
    );
    assert!(next(&mut mail).await.contains("To: equipo@example.com"));

    let (_, listed) = api
        .act(
            "ana",
            tenant,
            "GET",
            "/v1/web/messages?q=zoe&status=new",
            NOTHING,
        )
        .await;
    assert_eq!(listed["meta"]["total"], 2);
    let id = listed["data"][0]["id"].as_str().unwrap().to_owned();
    // Los enlaces de los avisos abren un solo mensaje.
    let only = format!("/v1/web/messages?id={id}");
    let (_, body) = api.act("ana", tenant, "GET", &only, NOTHING).await;
    assert_eq!(
        (&body["meta"]["total"], &body["data"][0]["id"]),
        (&json!(1), &json!(id))
    );
    let answer = json!({ "subject": " Re:\n Web ", "content": "Hola\nZoe" });
    let (status, body) = api
        .act(
            "ana",
            tenant,
            "POST",
            &format!("/v1/web/messages/{id}/reply"),
            answer,
        )
        .await;
    assert_eq!(
        (status, &body["data"]["status"]),
        (StatusCode::OK, &json!("replied")),
        "{body}"
    );
    let reply = next(&mut mail).await;
    assert!(reply.contains("Subject: Re: Web") && !reply.contains("Auto-Submitted"));

    let sent = format!("/v1/web/sent-emails?message_id={id}");
    let (_, body) = api.act("ana", tenant, "GET", &sent, NOTHING).await;
    assert_eq!(
        (&body["data"][0]["status"], &body["data"][0]["to_email"]),
        (&json!("sent"), &json!("Zoe@example.com"))
    );
    let detail = format!(
        "/v1/web/sent-emails/{}",
        body["data"][0]["id"].as_str().unwrap()
    );
    let (_, body) = api.act("ana", tenant, "GET", &detail, NOTHING).await;
    let html = body["data"]["html"].as_str().unwrap();
    assert!(html.contains("Luz</strong>") && html.contains("Hola &lt;b&gt;"));
    let (_, body) = api
        .act("ana", tenant, "GET", "/v1/web/summary", NOTHING)
        .await;
    assert_eq!(
        (
            &body["data"]["new_messages"],
            &body["data"]["pending_comments"]
        ),
        (&json!(1), &json!(0))
    );
}

#[sqlx::test]
async fn asigna_mensajes_y_avisa_si_no_hay_correo(db: MySqlPool) {
    let (api, tenant) = site(db, &[]).await;
    let body = json!({ "name": "Zoe", "phone": "+591 70000000", "locale": "es", "consent": true });
    assert_eq!(
        send(&api, "1.1.1.1", "/v1/site/messages", &body).await,
        StatusCode::ACCEPTED
    );
    let mut with_email = body.clone();
    with_email["email"] = json!("zoe@example.com");
    assert_eq!(
        send(&api, "1.1.1.1", "/v1/site/messages", &with_email).await,
        StatusCode::ACCEPTED
    );
    let (_, listed) = api
        .act("ana", tenant, "GET", "/v1/web/messages", NOTHING)
        .await;
    for message in listed["data"].as_array().unwrap() {
        let path = format!("/v1/web/messages/{}/reply", message["id"].as_str().unwrap());
        let answer = json!({ "subject": "Hola", "content": "Hola" });
        let (status, error) = api.act("ana", tenant, "POST", &path, answer).await;
        let expected = if message["email"].is_null() {
            "no_email"
        } else {
            "mail_not_configured"
        };
        assert_eq!(
            (status, &error["code"]),
            (StatusCode::CONFLICT, &json!(expected))
        );
    }

    let path = format!(
        "/v1/web/messages/{}",
        listed["data"][0]["id"].as_str().unwrap()
    );
    let (_, team) = api.act("ana", tenant, "GET", "/v1/web/team", NOTHING).await;
    assert_eq!(team["data"].as_array().unwrap().len(), 3);
    let patch = json!({ "assigned_to": team["data"][0]["id"], "internal_notes": "Llamar" });
    let (_, body) = api.act("ana", tenant, "PATCH", &path, patch).await;
    assert_eq!(
        (&body["data"]["assigned_name"], &body["data"]["status"]),
        (&team["data"][0]["full_name"], &json!("new"))
    );
    let (_, body) = api
        .act(
            "ana",
            tenant,
            "PATCH",
            &path,
            json!({ "status": "replied", "assigned_to": null }),
        )
        .await;
    let message = &body["data"];
    assert!(message["assigned_to"].is_null() && message["replied_at"].is_string());
    assert_eq!(message["internal_notes"], "Llamar");
    let (status, _) = api
        .act(
            "ana",
            tenant,
            "PATCH",
            &path,
            json!({ "assigned_to": Uuid::now_v7() }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        api.act("caro", tenant, "GET", "/v1/web/messages", NOTHING)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
}

#[sqlx::test]
async fn exige_la_verificacion_contra_spam(db: MySqlPool) {
    let router = Router::new().route(
        "/",
        post(async |Json(body): Json<Value>| {
            let valid = body["secret"] == "secreto"
                && body["response"] == "bueno"
                && body["remoteip"] == "1.1.1.1";
            Json(json!({ "success": valid }))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let env = [
        ("TURNSTILE_SECRET", "secreto"),
        ("TURNSTILE_URL", url.as_str()),
    ];
    let (api, _) = site(db, &env).await;
    let mut body = json!({ "name": "Zoe", "locale": "es", "consent": true });
    assert_eq!(
        send(&api, "1.1.1.1", "/v1/site/messages", &body).await,
        StatusCode::BAD_REQUEST
    );
    for (token, expected) in [
        ("malo", StatusCode::BAD_REQUEST),
        ("bueno", StatusCode::ACCEPTED),
    ] {
        body["turnstile_token"] = json!(token);
        assert_eq!(
            send(&api, "1.1.1.1", "/v1/site/messages", &body).await,
            expected
        );
    }
}
