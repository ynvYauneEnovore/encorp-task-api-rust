use axum::{Json, extract::State};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, FromRow};
use utoipa::{IntoParams, ToSchema};

use super::commit::references;
use crate::{
    access::{Permission, TenantContext},
    error::{ApiResult, Problem},
    http::{Data, Page, Paging, Path, Query},
    id::Id,
    projects::VISIBLE,
    state::AppState,
    tasks,
};

#[derive(Serialize, ToSchema, FromRow)]
pub struct Commit {
    pub commit_id: String,
    pub repository_id: Id,
    pub repository: String,
    pub project_id: Id,
    pub author: String,
    pub message: String,
    /// Explicación en lenguaje sencillo, si se generó.
    pub summary: Option<String>,
    /// Tarea creada a partir de este commit.
    pub task_id: Option<Id>,
    pub created_at: DateTime<Utc>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CommitFilter {
    #[param(value_type = Option<Uuid>)]
    project_id: Option<Id>,
}

const COLUMNS: &str =
    "g.commit_id, g.repository_id, g.repository, r.project_id, g.author, g.message,
     g.summary_es AS summary, g.task_id, g.created_at";
const FROM: &str = "FROM github_push_events g
     JOIN repositories r ON r.id = g.repository_id
     JOIN projects p ON p.id = r.project_id";

/// Commits de los proyectos visibles, los más recientes primero
#[utoipa::path(get, path = "/commits", tag = "github", security(("keycloak" = [])),
    params(Paging, CommitFilter, ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Page<Commit>)))]
pub async fn list(
    State(state): State<AppState>,
    tenant: TenantContext,
    Query(paging): Query<Paging>,
    Query(filter): Query<CommitFilter>,
) -> ApiResult<Json<Page<Commit>>> {
    tenant.require(Permission::ProjectRead)?;
    let condition = format!("{VISIBLE} AND (? IS NULL OR p.id = ?)");
    let total = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT COUNT(*) {FROM} WHERE {condition}"
    )))
    .bind(tenant.tenant_id)
    .bind(tenant.sees_all_projects())
    .bind(tenant.membership_id)
    .bind(filter.project_id)
    .bind(filter.project_id)
    .fetch_one(&state.db)
    .await?;
    let data = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLUMNS} {FROM} WHERE {condition} ORDER BY g.created_at DESC, g.id DESC LIMIT ? OFFSET ?"
    )))
    .bind(tenant.tenant_id)
    .bind(tenant.sees_all_projects())
    .bind(tenant.membership_id)
    .bind(filter.project_id)
    .bind(filter.project_id)
    .bind(paging.limit())
    .bind(paging.offset())
    .fetch_all(&state.db)
    .await?;
    Ok(Json(Page {
        data,
        meta: paging.meta(total),
    }))
}

/// Commits que crearon la tarea o que la citan
#[utoipa::path(get, path = "/tasks/{id}/commits", tag = "github", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Data<Vec<Commit>>), (status = 404, body = Problem)))]
pub async fn of_task(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
) -> ApiResult<Json<Data<Vec<Commit>>>> {
    tenant.require(Permission::TaskRead)?;
    let task = tasks::find(&state.db, &tenant, id).await?;
    let mut data: Vec<Commit> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLUMNS} {FROM} WHERE p.id = ? AND (g.task_id = ? OR INSTR(g.message, ?) > 0)
         ORDER BY g.created_at DESC, g.id DESC LIMIT 200"
    )))
    .bind(task.project_id)
    .bind(id)
    .bind(&task.reference)
    .fetch_all(&state.db)
    .await?;
    // La base encuentra WEB-1 también dentro de WEB-12.
    if let Some((key, number)) = task.reference.rsplit_once('-') {
        data.retain(|commit| {
            commit.task_id == Some(id)
                || references(&commit.message, key)
                    .iter()
                    .any(|reference| reference.number.to_string() == number)
        });
    }
    Ok(Json(Data { data }))
}
