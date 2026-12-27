use axum::{Json, extract::State};
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{FromRow, MySqlConnection};
use utoipa::ToSchema;

use super::Task;
use crate::{
    access::{Permission, TenantContext},
    error::{ApiResult, Problem},
    http::{Page, Paging, Path, Query},
    id::Id,
    state::AppState,
};

#[derive(Serialize, ToSchema, FromRow)]
pub struct TaskEvent {
    pub id: Id,
    #[sqlx(rename = "type")]
    #[serde(rename = "type")]
    #[schema(example = "FIELD")]
    pub kind: String,
    #[schema(example = "status")]
    pub field: Option<String>,
    pub old_value: Option<String>,
    pub new_value: Option<String>,
    pub actor_name: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Change {
    pub field: Option<&'static str>,
    pub old: Option<String>,
    pub new: Option<String>,
}

/// Diferencias visibles entre dos versiones de una tarea. De la descripción
/// solo se anota que cambió.
pub fn diff(before: &Task, after: &Task) -> Vec<Change> {
    let some = |value: &str| Some(value.to_owned());
    let labels = |task: &Task| (!task.labels.is_empty()).then(|| task.labels.join(", "));
    let mut changes = Vec::new();
    let mut push = |changed: bool, field, old, new| {
        if changed {
            let field = Some(field);
            changes.push(Change { field, old, new });
        }
    };
    push(
        before.title != after.title,
        "title",
        some(&before.title),
        some(&after.title),
    );
    push(
        before.description != after.description,
        "description",
        None,
        None,
    );
    push(
        before.status != after.status,
        "status",
        some(before.status.as_str()),
        some(after.status.as_str()),
    );
    push(
        before.priority != after.priority,
        "priority",
        some(before.priority.as_str()),
        some(after.priority.as_str()),
    );
    push(
        before.assigned_membership_id != after.assigned_membership_id,
        "assigned_membership_id",
        before.assignee_name.clone(),
        after.assignee_name.clone(),
    );
    push(
        before.milestone_id != after.milestone_id,
        "milestone_id",
        before.milestone_name.clone(),
        after.milestone_name.clone(),
    );
    push(
        before.due_date != after.due_date,
        "due_date",
        before.due_date.map(|d| d.to_string()),
        after.due_date.map(|d| d.to_string()),
    );
    push(
        before.labels != after.labels,
        "labels",
        labels(before),
        labels(after),
    );
    changes
}

fn clip(value: Option<String>) -> Option<String> {
    value.map(|v| v.chars().take(255).collect())
}

pub async fn record(
    tx: &mut MySqlConnection,
    actor: &TenantContext,
    task: Id,
    kind: &str,
    change: Change,
) -> ApiResult<()> {
    sqlx::query(
        "INSERT INTO task_events (id, task_id, actor_staff_id, actor_name, type, field, old_value, new_value)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Id::new())
    .bind(task)
    .bind(actor.staff_id)
    .bind(&actor.staff_name)
    .bind(kind)
    .bind(change.field)
    .bind(clip(change.old))
    .bind(clip(change.new))
    .execute(tx)
    .await?;
    Ok(())
}

/// Historial de una tarea, lo más reciente primero
#[utoipa::path(get, path = "/tasks/{id}/history", tag = "tareas", security(("keycloak" = [])),
    params(("id" = Uuid, Path), Paging, ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Page<TaskEvent>), (status = 404, body = Problem)))]
pub async fn list(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
    Query(paging): Query<Paging>,
) -> ApiResult<Json<Page<TaskEvent>>> {
    tenant.require(Permission::TaskRead)?;
    super::find(&state.db, &tenant, id).await?;
    let total = sqlx::query_scalar("SELECT COUNT(*) FROM task_events WHERE task_id = ?")
        .bind(id)
        .fetch_one(&state.db)
        .await?;
    let data = sqlx::query_as(
        "SELECT id, type, field, old_value, new_value, actor_name, created_at FROM task_events
         WHERE task_id = ? ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?",
    )
    .bind(id)
    .bind(paging.limit())
    .bind(paging.offset())
    .fetch_all(&state.db)
    .await?;
    Ok(Json(Page {
        data,
        meta: paging.meta(total),
    }))
}
