mod soporte;

use axum::http::StatusCode;
use serde_json::{Value, json};
use soporte::Api;
use sqlx::MySqlPool;
use uuid::Uuid;

/// Organización con una administradora y un proyecto WEB.
async fn setup(db: MySqlPool) -> (Api, Uuid, Uuid) {
    let api = Api::new(db).await;
    let tenant = api.tenant("mia").await;
    api.member("ana", tenant, "ADMIN", true).await;
    let web = api.project("ana", tenant, "WEB").await;
    (api, tenant, web)
}

async fn task(api: &Api, tenant: Uuid, project: Uuid, title: &str) -> Uuid {
    let body = json!({ "project_id": project, "title": title });
    api.created("ana", tenant, "/v1/tasks", body).await
}

#[sqlx::test]
async fn cada_proyecto_numera_sus_tareas(db: MySqlPool) {
    let (api, tenant, web) = setup(db).await;
    let other = api.project("ana", tenant, "API").await;
    for (project, expected) in [(web, "WEB-1"), (web, "WEB-2"), (other, "API-1")] {
        let id = task(&api, tenant, project, "Algo").await;
        let (_, body) = api
            .act(
                "ana",
                tenant,
                "GET",
                &format!("/v1/tasks/{id}"),
                Value::Null,
            )
            .await;
        assert_eq!(body["data"]["reference"], expected);
    }
}

#[sqlx::test]
async fn numeros_unicos_aunque_se_creen_a_la_vez(db: MySqlPool) {
    let (api, tenant, web) = setup(db).await;
    let body = json!({ "project_id": web, "title": "A la vez" });
    let create = || api.act("ana", tenant, "POST", "/v1/tasks", body.clone());
    let results = tokio::join!(create(), create(), create(), create());
    let mut references = [results.0, results.1, results.2, results.3].map(|(status, body)| {
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["data"]["reference"].as_str().unwrap().to_owned()
    });
    references.sort();
    assert_eq!(references, ["WEB-1", "WEB-2", "WEB-3", "WEB-4"]);
}

#[sqlx::test]
async fn rechaza_enlaces_de_otra_organizacion_o_proyecto(db: MySqlPool) {
    let (api, tenant, web) = setup(db).await;
    let foreign = api.tenant("ajena").await;
    let outsider = api.member("caro", foreign, "ADMIN", true).await;
    let foreign_project = api.project("caro", foreign, "EXT").await;
    let other = api.project("ana", tenant, "API").await;
    let other_task = task(&api, tenant, other, "Otra").await;
    let milestone = api
        .created(
            "ana",
            tenant,
            &format!("/v1/projects/{other}/milestones"),
            json!({ "name": "v1" }),
        )
        .await;

    for (body, expected) in [
        (
            json!({ "project_id": foreign_project, "title": "x" }),
            StatusCode::NOT_FOUND,
        ),
        (
            json!({ "project_id": web, "title": "x", "assigned_membership_id": outsider }),
            StatusCode::NOT_FOUND,
        ),
        (
            json!({ "project_id": web, "title": "x", "milestone_id": milestone }),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({ "project_id": web, "title": "x", "parent_task_id": other_task }),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({ "project_id": web, "title": " " }),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let (status, response) = api.act("ana", tenant, "POST", "/v1/tasks", body).await;
        assert_eq!(status, expected, "{response}");
    }
    let path = format!("/v1/tasks/{other_task}");
    for method in ["GET", "DELETE"] {
        let (status, _) = api.act("caro", foreign, method, &path, Value::Null).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}

#[sqlx::test]
async fn un_colaborador_ve_sus_proyectos_y_lo_asignado(db: MySqlPool) {
    let (api, tenant, web) = setup(db).await;
    let beto = api.member("beto", tenant, "USER", true).await;
    let hidden = task(&api, tenant, web, "Oculta").await;
    let mine = task(&api, tenant, web, "Suya").await;
    let path = format!("/v1/tasks/{mine}");
    let assign = json!({ "assigned_membership_id": beto });
    api.act("ana", tenant, "PATCH", &path, assign).await;

    let (_, body) = api
        .act("beto", tenant, "GET", "/v1/tasks", Value::Null)
        .await;
    assert_eq!(
        (&body["meta"]["total"], &body["data"][0]["title"]),
        (&json!(1), &json!("Suya"))
    );
    let (status, _) = api
        .act(
            "beto",
            tenant,
            "GET",
            &format!("/v1/tasks/{hidden}"),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = api.act("beto", tenant, "DELETE", &path, Value::Null).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Al soltarla deja de verla, pero el cambio se confirma.
    let release = json!({ "assigned_membership_id": null });
    let (status, body) = api.act("beto", tenant, "PATCH", &path, release).await;
    assert_eq!(
        (status, &body["data"]["assignee_name"]),
        (StatusCode::OK, &Value::Null)
    );
    let (status, _) = api.act("beto", tenant, "GET", &path, Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn editar_cambia_solo_lo_enviado_y_queda_en_el_historial(db: MySqlPool) {
    let (api, tenant, web) = setup(db).await;
    let body = json!({ "project_id": web, "title": "Título", "due_date": "2030-01-31", "labels": ["API"] });
    let id = api.created("ana", tenant, "/v1/tasks", body).await;
    let path = format!("/v1/tasks/{id}");
    let patch = json!({ "status": "DONE", "due_date": null });
    let (_, body) = api.act("ana", tenant, "PATCH", &path, patch.clone()).await;
    assert_eq!(body["data"]["due_date"], Value::Null);
    assert_eq!(body["data"]["labels"], json!(["api"]));
    api.act("ana", tenant, "PATCH", &path, patch).await;

    let (_, body) = api
        .act(
            "ana",
            tenant,
            "GET",
            &format!("{path}/history"),
            Value::Null,
        )
        .await;
    assert_eq!(body["meta"]["total"], 3, "{body}");
    let status = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["field"] == "status")
        .unwrap();
    assert_eq!(
        (&status["old_value"], &status["new_value"]),
        (&json!("BACKLOG"), &json!("DONE"))
    );
}

#[sqlx::test]
async fn filtra_busca_y_cuenta(db: MySqlPool) {
    let (api, tenant, web) = setup(db).await;
    for body in [
        json!({ "project_id": web, "title": "Pagar 100%", "due_date": "2020-01-01", "labels": ["caja"] }),
        json!({ "project_id": web, "title": "Pagar 100 veces", "priority": "HIGH" }),
        json!({ "project_id": web, "title": "Lista", "status": "DONE", "due_date": "2020-01-01" }),
    ] {
        api.created("ana", tenant, "/v1/tasks", body).await;
    }
    for (query, total) in [
        ("q=100%25", 1),
        ("q=web-2", 1),
        ("label=Caja", 1),
        ("label=caj", 0),
        ("priority=HIGH", 1),
        ("scope=overdue", 1),
        ("scope=mine", 0),
        ("without_milestone=true&limit=1", 3),
    ] {
        let (_, body) = api
            .act(
                "ana",
                tenant,
                "GET",
                &format!("/v1/tasks?{query}"),
                Value::Null,
            )
            .await;
        assert_eq!(body["meta"]["total"], total, "{query}: {body}");
    }
    let (_, body) = api
        .act("ana", tenant, "GET", "/v1/tasks/counts", Value::Null)
        .await;
    assert_eq!(body["data"], json!({ "all": 3, "mine": 0, "overdue": 1 }));
}

#[sqlx::test]
async fn subtareas_de_un_nivel_que_se_eliminan_con_la_principal(db: MySqlPool) {
    let (api, tenant, web) = setup(db).await;
    let parent = task(&api, tenant, web, "Principal").await;
    let child_of = |id: Uuid| json!({ "project_id": web, "title": "Hija", "parent_task_id": id });
    let child = api
        .created("ana", tenant, "/v1/tasks", child_of(parent))
        .await;
    let (status, _) = api
        .act("ana", tenant, "POST", "/v1/tasks", child_of(child))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let other = task(&api, tenant, web, "Otra").await;
    for (id, new_parent) in [(parent, other), (other, other)] {
        let patch = json!({ "parent_task_id": new_parent });
        let (status, _) = api
            .act("ana", tenant, "PATCH", &format!("/v1/tasks/{id}"), patch)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    let (status, _) = api
        .act(
            "ana",
            tenant,
            "DELETE",
            &format!("/v1/tasks/{parent}"),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = api
        .act(
            "ana",
            tenant,
            "GET",
            &format!("/v1/tasks/{child}"),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn las_dependencias_no_forman_circulos(db: MySqlPool) {
    let (api, tenant, web) = setup(db).await;
    let a = task(&api, tenant, web, "A").await;
    let b = task(&api, tenant, web, "B").await;
    let link = |task: Uuid, blocker: Uuid| format!("/v1/tasks/{task}/dependencies/{blocker}");
    for _ in 0..2 {
        let (status, _) = api
            .act("ana", tenant, "PUT", &link(a, b), Value::Null)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    let (status, body) = api
        .act("ana", tenant, "PUT", &link(b, a), Value::Null)
        .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("dependency_cycle"))
    );
    let (_, body) = api
        .act(
            "ana",
            tenant,
            "GET",
            &format!("/v1/tasks/{b}/dependencies"),
            Value::Null,
        )
        .await;
    assert_eq!(body["data"]["blocking"][0]["id"], json!(a));
    api.act("ana", tenant, "DELETE", &link(a, b), Value::Null)
        .await;
    let (status, _) = api
        .act("ana", tenant, "PUT", &link(b, a), Value::Null)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[sqlx::test]
async fn los_hitos_muestran_su_avance(db: MySqlPool) {
    let (api, tenant, web) = setup(db).await;
    let list = format!("/v1/projects/{web}/milestones");
    let bad = json!({ "name": "v1", "start_date": "2030-02-01", "due_date": "2030-01-01" });
    let (status, _) = api.act("ana", tenant, "POST", &list, bad).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let id = api
        .created(
            "ana",
            tenant,
            &list,
            json!({ "name": "v1", "due_date": "2030-01-01" }),
        )
        .await;
    for status in ["DONE", "TODO"] {
        let body = json!({ "project_id": web, "title": "x", "milestone_id": id, "status": status });
        api.created("ana", tenant, "/v1/tasks", body).await;
    }
    let (_, body) = api.act("ana", tenant, "GET", &list, Value::Null).await;
    let milestone = &body["data"][0];
    assert_eq!(
        (&milestone["total_tasks"], &milestone["done_tasks"]),
        (&json!(2), &json!(1))
    );
    let (status, _) = api
        .act(
            "ana",
            tenant,
            "DELETE",
            &format!("/v1/milestones/{id}"),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = api
        .act(
            "ana",
            tenant,
            "GET",
            "/v1/tasks?without_milestone=true",
            Value::Null,
        )
        .await;
    assert_eq!(body["meta"]["total"], 2);
}
