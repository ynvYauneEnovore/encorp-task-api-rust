mod soporte;

use axum::http::StatusCode;
use encorp_task_api::{tasks::today, templates::run_due};
use serde_json::{Value, json};
use soporte::Api;
use sqlx::MySqlPool;

#[sqlx::test]
async fn crea_la_tarea_recurrente_una_vez_por_fecha(db: MySqlPool) {
    let api = Api::new(db).await;
    let tenant = api.tenant("mia").await;
    api.member("ana", tenant, "ADMIN", true).await;
    let beto = api.member("beto", tenant, "MANAGER", true).await;
    let web = api.project("ana", tenant, "WEB").await;
    let path = format!("/v1/projects/{web}/templates");
    let mut template = json!({
        "name": "Semanal", "title": "Desplegar", "labels": ["Deploy"], "checklist": ["Probar", "Avisar"],
        "assigned_membership_id": beto, "due_in_days": 2, "recurrence": "WEEKLY",
        "starts_on": today() - chrono::Days::new(7),
    });
    let id = api.created("ana", tenant, &path, template.clone()).await;
    let path = format!("/v1/templates/{id}");

    let (first, second) = tokio::join!(run_due(&api.state), run_due(&api.state));
    assert_eq!(first.unwrap() + second.unwrap(), 1);
    let (_, body) = api
        .act("ana", tenant, "GET", "/v1/tasks", Value::Null)
        .await;
    assert_eq!(body["meta"]["total"], 3);
    let main = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["title"] == "Desplegar")
        .unwrap();
    assert_eq!(
        (&main["status"], &main["labels"]),
        (&json!("TODO"), &json!(["deploy"]))
    );
    assert_eq!(main["due_date"], json!(today() + chrono::Days::new(2)));
    let next = json!(today() + chrono::Days::new(7));

    // Editarla el mismo día no la repite; pausarla quita la próxima fecha.
    let (status, body) = api.act("ana", tenant, "PUT", &path, template.clone()).await;
    assert_eq!(
        (status, &body["data"]["next_run"]),
        (StatusCode::OK, &next),
        "{body}"
    );
    template["active"] = json!(false);
    let (_, body) = api.act("ana", tenant, "PUT", &path, template).await;
    assert_eq!(body["data"]["next_run"], Value::Null);
    assert_eq!(run_due(&api.state).await.unwrap(), 0);

    let (status, _) = api
        .act("beto", tenant, "POST", &format!("{path}/run"), Value::Null)
        .await;
    assert_eq!(status, StatusCode::CREATED);
}

#[sqlx::test]
async fn protege_las_plantillas(db: MySqlPool) {
    let api = Api::new(db).await;
    let tenant = api.tenant("mia").await;
    api.member("ana", tenant, "ADMIN", true).await;
    let web = api.project("ana", tenant, "WEB").await;
    let path = format!("/v1/projects/{web}/templates");
    let id = api
        .created(
            "ana",
            tenant,
            &path,
            json!({ "name": "Una", "title": "Una" }),
        )
        .await;
    for bad in [
        json!({ "due_in_days": 366 }),
        json!({ "checklist": [""] }),
        json!({ "recurrence": "HOURLY" }),
    ] {
        let mut body = json!({ "name": "Una", "title": "Una" });
        body.as_object_mut()
            .unwrap()
            .extend(bad.as_object().unwrap().clone());
        assert_eq!(
            api.act("ana", tenant, "POST", &path, body).await.0,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    let other = api.tenant("otra").await;
    api.member("caro", other, "ADMIN", true).await;
    let path = format!("/v1/templates/{id}");
    for (method, path) in [("DELETE", path.clone()), ("POST", format!("{path}/run"))] {
        assert_eq!(
            api.act("caro", other, method, &path, Value::Null).await.0,
            StatusCode::NOT_FOUND
        );
    }
}
