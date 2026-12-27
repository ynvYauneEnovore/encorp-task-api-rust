use axum::{Json, body::Bytes, extract::State, http::HeaderMap};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{FromRow, MySqlPool};

use super::{
    commit::{PushedCommit, first_line, references},
    explain::{self, Pending},
};
use crate::{
    access::Actor,
    error::{ApiResult, AppError, Problem},
    id::Id,
    projects,
    push::{Message, PushEvent},
    state::AppState,
    tasks::{self, NewTask, Task},
};

pub const MAX_BYTES: usize = 25 * 1024 * 1024;
/// Commits de un mismo envío que se explican con IA.
const MAX_EXPLAINED: usize = 10;

enum Registered {
    Repeated,
    /// Con la tarea que creó, si creó una.
    New(Actor, Option<Box<Task>>),
}

#[derive(Deserialize)]
struct RepositoryRef {
    full_name: String,
}

#[derive(Deserialize)]
struct Push {
    repository: RepositoryRef,
    #[serde(rename = "ref", default)]
    reference: String,
    #[serde(default)]
    commits: Vec<PushedCommit>,
}

#[derive(Deserialize)]
struct WorkflowEvent {
    action: String,
    repository: RepositoryRef,
    workflow_run: WorkflowRun,
}

#[derive(Deserialize)]
struct WorkflowRun {
    name: Option<String>,
    head_branch: Option<String>,
    conclusion: Option<String>,
    html_url: Option<String>,
}

#[derive(FromRow)]
struct Linked {
    id: Id,
    full_name: String,
    project_id: Id,
    creates_tasks: bool,
    key_code: String,
    tenant_id: Id,
}

async fn linked(db: &MySqlPool, name: &str) -> sqlx::Result<Option<Linked>> {
    sqlx::query_as(
        "SELECT r.id, r.full_name, r.project_id, r.creates_tasks, p.key_code, p.tenant_id
         FROM repositories r JOIN projects p ON p.id = r.project_id AND p.deleted_at IS NULL
         WHERE r.full_name = ?",
    )
    .bind(name)
    .fetch_optional(db)
    .await
}

fn parse<'a, T: Deserialize<'a>>(body: &'a [u8]) -> ApiResult<T> {
    serde_json::from_slice(body).map_err(|e| AppError::BadRequest("invalid_body", e.to_string()))
}

/// Eventos de GitHub: `push` y `workflow_run`. Se autentica con la firma del cuerpo
#[utoipa::path(post, path = "/webhooks/github", tag = "github", request_body = Object,
    params(("X-Hub-Signature-256" = String, Header), ("X-GitHub-Event" = String, Header)),
    responses((status = 200, body = Object), (status = 401, body = Problem)))]
pub async fn receive(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
    };
    if !state
        .github
        .signed_by_github(&body, header("x-hub-signature-256"))
    {
        return Err(AppError::Unauthorized(
            "invalid_signature",
            "La firma no es válida.",
        ));
    }
    let processed = match header("x-github-event") {
        "push" => push(&state, parse(&body)?).await?,
        "workflow_run" => build(&state, parse(&body)?).await?,
        _ => false,
    };
    Ok(Json(json!({ "received": true, "processed": processed })))
}

async fn push(state: &AppState, push: Push) -> ApiResult<bool> {
    let Some(repository) = linked(&state.db, &push.repository.full_name).await? else {
        return Ok(false);
    };
    let branch = push.reference.strip_prefix("refs/heads/");
    let mut pending = Vec::new();
    for commit in push.commits.into_iter().filter(|commit| commit.distinct) {
        // Un commit que falla no impide registrar los demás.
        match register(state, &repository, branch, &commit).await {
            Ok(Registered::Repeated) => {}
            Ok(Registered::New(actor, task)) => pending.push(Pending {
                actor,
                repository_id: repository.id,
                repository: repository.full_name.clone(),
                commit,
                task: task.map(|task| *task),
            }),
            Err(error) => {
                tracing::error!(%error, commit = commit.short_id(), "no se pudo procesar el commit");
            }
        }
    }
    if let Some(last) = pending.last() {
        let audience = projects::audience(&state.db, repository.project_id).await?;
        state.push.send(
            &state.db,
            audience,
            commits_message(&repository, branch, pending.len(), last),
        );
    }
    pending.truncate(MAX_EXPLAINED);
    explain::in_background(state, pending);
    Ok(true)
}

/// Un solo aviso por envío, aunque traiga muchos commits.
fn commits_message(
    repository: &Linked,
    branch: Option<&str>,
    count: usize,
    last: &Pending,
) -> Message {
    let place = match branch {
        Some(branch) => format!("{} ({branch})", repository.full_name),
        None => repository.full_name.clone(),
    };
    Message {
        event: PushEvent::Commit,
        title: match count {
            1 => format!("Nuevo commit en {place}"),
            count => format!("{count} commits en {place}"),
        },
        body: format!("{} · {}", last.actor.name, first_line(&last.commit.message)),
        data: json!({ "screen": "activity", "project_id": repository.project_id }),
    }
}

async fn register(
    state: &AppState,
    repository: &Linked,
    branch: Option<&str>,
    commit: &PushedCommit,
) -> ApiResult<Registered> {
    let inserted = sqlx::query(
        "INSERT IGNORE INTO github_push_events (repository_id, commit_id, repository, author, message, created_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(repository.id)
    .bind(&commit.id)
    .bind(&repository.full_name)
    .bind(commit.author_name())
    .bind(&commit.message)
    .bind(commit.timestamp.unwrap_or_else(Utc::now))
    .execute(&state.db)
    .await?
    .rows_affected();
    // GitHub reenvía los webhooks: lo que ya está registrado no se repite.
    if inserted == 0 {
        return Ok(Registered::Repeated);
    }
    let actor = Actor {
        tenant_id: repository.tenant_id,
        staff_id: None,
        name: commit.author_name().chars().take(150).collect(),
    };
    for reference in references(&commit.message, &repository.key_code) {
        if reference.closes {
            let line = first_line(&commit.message);
            tasks::close_by_commit(
                state,
                &actor,
                repository.project_id,
                reference.number,
                &commit.id,
                line,
            )
            .await?;
        }
    }
    let mut created = None;
    if repository.creates_tasks && commit.deserves_task(&repository.key_code) {
        let task = NewTask {
            description: Some(commit.task_description(&repository.full_name, branch)),
            labels: commit.task_labels(&repository.full_name),
            ..NewTask::titled(repository.project_id, commit.task_title())
        };
        let task = tasks::insert(state, &actor, task).await?;
        sqlx::query(
            "UPDATE github_push_events SET task_id = ? WHERE repository_id = ? AND commit_id = ?",
        )
        .bind(task.id)
        .bind(repository.id)
        .bind(&commit.id)
        .execute(&state.db)
        .await?;
        created = Some(Box::new(task));
    }
    let payload = json!({
        "project_id": repository.project_id,
        "repository_id": repository.id,
        "commit_id": commit.id,
    });
    state
        .realtime
        .tenant(repository.tenant_id, "github_push", payload)
        .await;
    Ok(Registered::New(actor, created))
}

async fn build(state: &AppState, event: WorkflowEvent) -> ApiResult<bool> {
    if event.action != "completed" {
        return Ok(false);
    }
    let Some(repository) = linked(&state.db, &event.repository.full_name).await? else {
        return Ok(false);
    };
    let run = event.workflow_run;
    let conclusion = match run.conclusion.as_deref() {
        Some("success") => "success",
        Some("failure" | "timed_out") => "failure",
        Some("cancelled") => "cancelled",
        _ => "other",
    };
    // Las compilaciones no se guardan, así que el aviso lleva todo y solo va a quien ve el proyecto.
    let payload = json!({
        "project_id": repository.project_id,
        "repository": repository.full_name,
        "workflow": run.name,
        "branch": run.head_branch,
        "conclusion": conclusion,
        "url": run.html_url,
    });
    let audience = projects::audience(&state.db, repository.project_id).await?;
    for &staff in &audience {
        state
            .realtime
            .staff(staff, "github_build", payload.clone())
            .await;
    }
    let (event, headline) = match conclusion {
        "success" => (PushEvent::Build, "Compilación exitosa"),
        "failure" => (PushEvent::BuildFailed, "Falló la compilación"),
        _ => return Ok(true),
    };
    let detail: Vec<String> = [run.name, run.head_branch].into_iter().flatten().collect();
    let message = Message {
        event,
        title: format!("{headline} en {}", repository.full_name),
        body: detail.join(" · "),
        data: json!({ "screen": "activity", "project_id": repository.project_id }),
    };
    state.push.send(&state.db, audience, message);
    Ok(true)
}
