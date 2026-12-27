use axum::{Json, extract::State};
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{AssertSqlSafe, FromRow};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    access::{Permission, TenantContext},
    error::ApiResult,
    http::{Page, Paging, Query},
    id::Id,
    projects::VISIBLE,
    state::AppState,
    text_enum,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(list))
}

text_enum! {
    pub enum ActivityKind {
        Commit => "commit",
        TaskCreated => "task_created",
        TaskMoved => "task_moved",
        TaskDone => "task_done",
    }
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct Activity {
    #[schema(example = "commit:120")]
    pub id: String,
    #[sqlx(try_from = "String")]
    pub kind: ActivityKind,
    pub project_id: Id,
    pub actor_name: Option<String>,
    /// Título de la tarea o primera línea del commit.
    pub title: String,
    /// En los commits.
    pub repository: Option<String>,
    /// En las tareas.
    pub task_id: Option<Id>,
    pub task_ref: Option<String>,
    /// Estado al que pasó la tarea.
    pub status: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// Commits y movimientos de tareas de los proyectos visibles, lo más reciente primero
#[utoipa::path(get, path = "/activity", tag = "móvil", security(("keycloak" = [])),
    params(Paging, ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Page<Activity>)))]
async fn list(
    State(state): State<AppState>,
    tenant: TenantContext,
    Query(paging): Query<Paging>,
) -> ApiResult<Json<Page<Activity>>> {
    tenant.require(Permission::ProjectRead)?;
    tenant.require(Permission::TaskRead)?;
    let commits = format!(
        "FROM github_push_events g
         JOIN repositories r ON r.id = g.repository_id
         JOIN projects p ON p.id = r.project_id
         WHERE {VISIBLE}"
    );
    let events = format!(
        "FROM task_events e
         JOIN tasks t ON t.id = e.task_id AND t.deleted_at IS NULL
         JOIN projects p ON p.id = t.project_id
         WHERE {VISIBLE} AND (e.type IN ('CREATED', 'CLOSED_BY_COMMIT') OR (e.type = 'FIELD' AND e.field = 'status'))"
    );
    let total = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT (SELECT COUNT(*) {commits}) + (SELECT COUNT(*) {events})"
    )))
    .bind(tenant.tenant_id)
    .bind(tenant.sees_all_projects())
    .bind(tenant.membership_id)
    .bind(tenant.tenant_id)
    .bind(tenant.sees_all_projects())
    .bind(tenant.membership_id)
    .fetch_one(&state.db)
    .await?;
    let data = sqlx::query_as(AssertSqlSafe(format!(
        "(SELECT CONCAT('commit:', g.id) AS id, 'commit' AS kind, p.id AS project_id, g.author AS actor_name,
                 SUBSTRING_INDEX(g.message, '\\n', 1) AS title, g.repository, NULL AS task_id, NULL AS task_ref,
                 NULL AS status, g.created_at {commits})
         UNION ALL
         (SELECT CONCAT('task:', e.id),
                 CASE WHEN e.type = 'CREATED' THEN 'task_created'
                      WHEN e.type = 'CLOSED_BY_COMMIT' OR e.new_value = 'DONE' THEN 'task_done'
                      ELSE 'task_moved' END,
                 p.id, e.actor_name, t.title, NULL, t.id, CONCAT(p.key_code, '-', t.sequence_num),
                 CASE e.type WHEN 'FIELD' THEN e.new_value WHEN 'CLOSED_BY_COMMIT' THEN 'DONE' END,
                 e.created_at {events})
         ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?"
    )))
    .bind(tenant.tenant_id)
    .bind(tenant.sees_all_projects())
    .bind(tenant.membership_id)
    .bind(tenant.tenant_id)
    .bind(tenant.sees_all_projects())
    .bind(tenant.membership_id)
    .bind(paging.limit())
    .bind(paging.offset())
    .fetch_all(&state.db)
    .await?;
    Ok(Json(Page {
        data,
        meta: paging.meta(total),
    }))
}
