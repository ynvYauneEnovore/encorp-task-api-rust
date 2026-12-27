mod soporte;

use std::time::Duration;

use axum::{
    Json, Router,
    body::Body,
    http::{Request, StatusCode, header},
    routing::post,
};
use serde_json::{Value, json};
use soporte::Api;
use sqlx::MySqlPool;
use tokio::{sync::mpsc, time::timeout};
use uuid::Uuid;

const NOTHING: Value = Value::Null;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nimagen";

/// GitHub falso: entrega por el canal cada reconstrucción pedida.
async fn fake_github() -> (String, mpsc::UnboundedReceiver<Value>) {
    let (sender, receiver) = mpsc::unbounded_channel();
    let router = Router::new().route(
        "/repos/org/sitio/actions/workflows/main.yml/dispatches",
        post(async move |Json(body): Json<Value>| {
            sender.send(body).unwrap();
            StatusCode::NO_CONTENT
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (url, receiver)
}

/// API cuyo sitio público es de la organización `mia`, con Ana como administradora.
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
    (api, tenant)
}

async fn author(api: &Api, tenant: Uuid) -> Uuid {
    let body = json!({ "name": "Ana", "slug": "ana" });
    api.created("ana", tenant, "/v1/web/authors", body).await
}

fn article(author: Uuid, slug: &str, status: &str) -> Value {
    json!({ "author_id": author, "status": status,
            "translations": [{ "locale": "es", "slug": slug, "title": slug, "content_md": "Hola" }] })
}

async fn upload(api: &Api, tenant: Uuid, path: &str, bytes: &[u8]) -> (StatusCode, Value) {
    let mut body =
        b"--limite\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a\"\r\n\r\n"
            .to_vec();
    body.extend_from_slice(bytes);
    body.extend_from_slice(b"\r\n--limite--\r\n");
    let token = api.keycloak.token("ana");
    let request = Request::put(path)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header("x-tenant-id", tenant.to_string())
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=limite")
        .body(Body::from(body))
        .unwrap();
    let (status, _, bytes) = api.raw(request).await;
    (status, serde_json::from_slice(&bytes).unwrap_or(NOTHING))
}

#[sqlx::test]
async fn publica_un_articulo_en_varios_idiomas(db: MySqlPool) {
    let (api, tenant) = site(db, &[]).await;
    let author = author(&api, tenant).await;
    let term = |slug: &str| json!({ "slug": slug, "name": slug });
    let news = api
        .created(
            "ana",
            tenant,
            "/v1/web/taxonomies/categories",
            term("noticias"),
        )
        .await;
    let rust = api
        .created("ana", tenant, "/v1/web/taxonomies/tags", term("rust"))
        .await;
    let mut body = article(author, "hola", "published");
    body["category_id"] = json!(news);
    body["tag_ids"] = json!([rust, rust]);
    body["translations"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "locale": "en", "slug": "hello", "title": "Hello" }));
    let id = api
        .created("ana", tenant, "/v1/web/posts", body.clone())
        .await;
    api.created(
        "ana",
        tenant,
        "/v1/web/posts",
        article(author, "borrador", "draft"),
    )
    .await;

    let (status, found) = api
        .get("/v1/site/posts?locale=en&category=noticias&tag=rust")
        .await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(
        (&found["meta"]["total"], &found["data"][0]["slug"]),
        (&json!(1), &json!("hello"))
    );
    assert!(found["data"][0].get("content_md").is_none());
    let (_, found) = api.get("/v1/site/posts/hola").await;
    let post = &found["data"];
    assert_eq!(
        (&post["content_md"], &post["reading_minutes"]),
        (&json!("Hola"), &json!(1))
    );
    assert_eq!(
        (&post["author"]["slug"], &post["category"]["slug"]),
        (&json!("ana"), &json!("noticias"))
    );
    assert_eq!(
        (&post["tags"][0]["slug"], &post["alternates"]),
        (&json!("rust"), &json!({ "es": "hola", "en": "hello" }))
    );
    for path in ["/v1/site/posts/hola?locale=en", "/v1/site/posts/borrador"] {
        assert_eq!(api.get(path).await.0, StatusCode::NOT_FOUND, "{path}");
    }
    assert_eq!(
        api.get("/v1/site/export").await.1["data"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // Volver a guardarlo conserva la fecha y la portada.
    let path = format!("/v1/web/posts/{id}");
    let (status, saved) = upload(&api, tenant, &format!("{path}/cover"), PNG).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let cover = saved["data"]["cover_url"].as_str().unwrap().to_owned();
    let request = Request::get(format!("/v1{cover}"))
        .body(Body::empty())
        .unwrap();
    let (status, headers, bytes) = api.raw(request).await;
    assert_eq!((status, bytes.as_slice()), (StatusCode::OK, PNG));
    assert_eq!(headers[header::CONTENT_TYPE], "image/png");
    let (_, again) = api.act("ana", tenant, "PUT", &path, body).await;
    assert_eq!(
        (&again["data"]["published_at"], &again["data"]["cover_url"]),
        (&saved["data"]["published_at"], &json!(cover))
    );
    assert_eq!(
        upload(&api, tenant, &format!("{path}/cover"), b"<svg>")
            .await
            .0,
        StatusCode::BAD_REQUEST
    );

    let (_, listed) = api
        .act(
            "ana",
            tenant,
            "GET",
            "/v1/web/posts?q=ell&status=published",
            NOTHING,
        )
        .await;
    assert_eq!(
        (&listed["meta"]["total"], &listed["data"][0]["locales"]),
        (&json!(1), &json!(["es", "en"]))
    );
    let (status, error) = api
        .act(
            "ana",
            tenant,
            "DELETE",
            &format!("/v1/web/authors/{author}"),
            NOTHING,
        )
        .await;
    assert_eq!(
        (status, &error["code"]),
        (StatusCode::CONFLICT, &json!("author_in_use"))
    );
    api.act(
        "ana",
        tenant,
        "DELETE",
        &format!("/v1/web/taxonomies/categories/{news}"),
        NOTHING,
    )
    .await;
    assert_eq!(
        api.get("/v1/site/posts/hola").await.1["data"]["category"],
        NOTHING
    );
}

#[sqlx::test]
async fn valida_y_respeta_permisos_y_organizaciones(db: MySqlPool) {
    let (api, tenant) = site(db, &[]).await;
    let own = author(&api, tenant).await;
    let other = api.tenant("otra").await;
    api.member("omar", other, "ADMIN", true).await;
    let foreign = api
        .created(
            "omar",
            other,
            "/v1/web/authors",
            json!({ "name": "Omar", "slug": "ana" }),
        )
        .await;

    let mut repeated = article(own, "a", "draft");
    let spanish = repeated["translations"][0].clone();
    repeated["translations"]
        .as_array_mut()
        .unwrap()
        .push(spanish);
    let mut english = article(own, "a", "draft");
    english["translations"][0]["locale"] = json!("en");
    for body in [
        repeated,
        english,
        article(own, "Mal Slug", "draft"),
        article(own, "a", "scheduled"),
        article(foreign, "a", "draft"),
    ] {
        let (status, error) = api.act("ana", tenant, "POST", "/v1/web/posts", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    }
    let id = api
        .created("ana", tenant, "/v1/web/posts", article(own, "a", "draft"))
        .await;
    let (status, _) = api
        .act(
            "ana",
            tenant,
            "POST",
            "/v1/web/posts",
            article(own, "a", "draft"),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let path = format!("/v1/web/posts/{id}");
    assert_eq!(
        api.act("omar", other, "GET", &path, NOTHING).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        api.act("omar", other, "DELETE", &path, NOTHING).await.0,
        StatusCode::NOT_FOUND
    );

    // Lo que publica otra organización no sale en este sitio.
    api.created(
        "omar",
        other,
        "/v1/web/posts",
        article(foreign, "ajeno", "published"),
    )
    .await;
    assert_eq!(api.get("/v1/site/posts").await.1["meta"]["total"], 0);
    assert_eq!(
        api.get("/v1/site/posts/ajeno").await.0,
        StatusCode::NOT_FOUND
    );

    api.member("beto", tenant, "USER", true).await;
    assert_eq!(
        api.act("beto", tenant, "GET", "/v1/web/posts", NOTHING)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(api.get("/v1/web/posts").await.0, StatusCode::UNAUTHORIZED);
}

#[sqlx::test]
async fn ordena_y_traduce_testimonios(db: MySqlPool) {
    let (api, tenant) = site(db, &[]).await;
    let quote = |name: &str, status: &str| {
        json!({ "author_name": name, "status": status, "rating": 5,
                "translations": [{ "locale": "es", "quote": "Muy bien", "author_role": "Gerente" }] })
    };
    let path = "/v1/web/testimonials";
    let mut first = quote("Uno", "published");
    first["translations"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "locale": "en", "quote": "Great" }));
    let one = api.created("ana", tenant, path, first).await;
    let two = api
        .created("ana", tenant, path, quote("Dos", "published"))
        .await;
    let draft = api
        .created("ana", tenant, path, quote("Tres", "draft"))
        .await;

    let names = |body: &Value| -> Vec<String> {
        let list = body["data"].as_array().unwrap().iter();
        list.map(|t| t["author_name"].as_str().unwrap().to_owned())
            .collect()
    };
    let (_, body) = api.get("/v1/site/testimonials?locale=en").await;
    assert_eq!(names(&body), ["Uno", "Dos"]);
    assert_eq!(
        (&body["data"][0]["quote"], &body["data"][1]["quote"]),
        (&json!("Great"), &json!("Muy bien"))
    );

    let order = format!("{path}/order");
    let (status, _) = api
        .act("ana", tenant, "PUT", &order, json!({ "ids": [two, one] }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = api
        .act(
            "ana",
            tenant,
            "PUT",
            &order,
            json!({ "ids": [two, draft, one] }),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = api.act("ana", tenant, "GET", path, NOTHING).await;
    assert_eq!(names(&body), ["Dos", "Tres", "Uno"]);
    assert_eq!(body["data"][2]["translations"][1]["quote"], "Great");

    let photo = format!("{path}/{one}/photo");
    let (_, body) = upload(&api, tenant, &photo, PNG).await;
    let url = format!("/v1{}", body["data"]["avatar_url"].as_str().unwrap());
    assert_eq!(api.get(&url).await.0, StatusCode::OK);
    assert_eq!(
        api.act("ana", tenant, "DELETE", &photo, NOTHING).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(api.get(&url).await.0, StatusCode::NOT_FOUND);
    let mut bad = quote("Malo", "draft");
    bad["rating"] = json!(6);
    assert_eq!(
        api.act("ana", tenant, "POST", path, bad).await.0,
        StatusCode::BAD_REQUEST
    );
}

#[sqlx::test]
async fn publica_lo_programado_y_reconstruye_una_vez(db: MySqlPool) {
    let (url, mut rebuilds) = fake_github().await;
    let env = [
        ("GITHUB_API_URL", url.as_str()),
        ("GITHUB_DISPATCH_TOKEN", "x"),
        ("WEB_SITE_REPO", "org/sitio"),
        ("WEB_SITE_DELAY_SECONDS", "1"),
    ];
    let (api, tenant) = site(db, &env).await;
    let author = author(&api, tenant).await;
    let wait = Duration::from_secs(5);
    for (slug, date) in [
        ("ya", "2020-01-01T00:00:00Z"),
        ("luego", "2999-01-01T00:00:00Z"),
    ] {
        let mut body = article(author, slug, "scheduled");
        body["published_at"] = json!(date);
        api.created("ana", tenant, "/v1/web/posts", body).await;
    }
    // Ya es visible aunque la revisión periódica todavía no haya pasado.
    assert_eq!(api.get("/v1/site/posts").await.1["meta"]["total"], 1);
    let publish = || encorp_task_api::web::rebuild::publish_due(&api.state);
    assert_eq!((publish().await.unwrap(), publish().await.unwrap()), (1, 0));
    // Otro cambio seguido se suma a la misma reconstrucción; un borrador no pide ninguna.
    api.created(
        "ana",
        tenant,
        "/v1/web/posts",
        article(author, "nuevo", "published"),
    )
    .await;
    let body = timeout(wait, rebuilds.recv()).await.unwrap().unwrap();
    assert_eq!(body, json!({ "ref": "main" }));
    api.created(
        "ana",
        tenant,
        "/v1/web/posts",
        article(author, "borrador", "draft"),
    )
    .await;
    assert!(
        timeout(Duration::from_millis(1500), rebuilds.recv())
            .await
            .is_err()
    );
}

#[sqlx::test]
async fn limita_las_lecturas_por_direccion(db: MySqlPool) {
    let (api, _) = site(db.clone(), &[]).await;
    let read = async |ip: &str| {
        let request = Request::get("/v1/site/testimonials").header("x-forwarded-for", ip);
        api.raw(request.body(Body::empty()).unwrap()).await.0
    };
    for i in 0..60 {
        // El cliente cambia lo que puede inventar, pero el proxy agrega su dirección real.
        assert_eq!(read(&format!("9.9.9.{i}, 1.1.1.1")).await, StatusCode::OK);
    }
    assert_eq!(
        read("8.8.8.8, 1.1.1.1").await,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(read("2.2.2.2").await, StatusCode::OK);

    let without_site = Api::new(db).await;
    assert_eq!(
        without_site.get("/v1/site/posts").await.0,
        StatusCode::NOT_FOUND
    );
}
