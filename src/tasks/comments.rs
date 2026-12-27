use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, FromRow};
use utoipa::ToSchema;

use crate::{
    access::{Permission, TenantContext},
    error::{ApiResult, AppError, Problem},
    http::{Body, Data, Page, Paging, Path, Query, text},
    id::Id,
    state::AppState,
};

#[derive(Serialize, ToSchema, FromRow)]
pub struct Comment {
    pub id: Id,
    pub author_membership_id: Id,
    pub author_name: String,
    pub author_avatar_url: Option<String>,
    pub content: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Deserialize, ToSchema)]
pub struct NewComment {
    content: String,
}

const SELECT: &str = "SELECT c.id, c.author_membership_id, s.full_name AS author_name,
        s.avatar_url AS author_avatar_url, c.content, c.created_at
     FROM task_comments c
     JOIN memberships m ON m.id = c.author_membership_id
     JOIN staff s ON s.id = m.staff_id";

/// Comentarios de una tarea, del más antiguo al más nuevo
#[utoipa::path(get, path = "/tasks/{id}/comments", tag = "colaboración", security(("keycloak" = [])),
    params(("id" = Uuid, Path), Paging, ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Page<Comment>), (status = 404, body = Problem)))]
pub async fn list(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(task_id): Path<Id>,
    Query(paging): Query<Paging>,
) -> ApiResult<Json<Page<Comment>>> {
    tenant.require(Permission::TaskRead)?;
    super::find(&state.db, &tenant, task_id).await?;
    let total = sqlx::query_scalar("SELECT COUNT(*) FROM task_comments WHERE task_id = ?")
        .bind(task_id)
        .fetch_one(&state.db)
        .await?;
    let data = sqlx::query_as(AssertSqlSafe(format!(
        "{SELECT} WHERE c.task_id = ? ORDER BY c.created_at, c.id LIMIT ? OFFSET ?"
    )))
    .bind(task_id)
    .bind(paging.limit())
    .bind(paging.offset())
    .fetch_all(&state.db)
    .await?;
    Ok(Json(Page {
        data,
        meta: paging.meta(total),
    }))
}

/// Comenta una tarea
#[utoipa::path(post, path = "/tasks/{id}/comments", tag = "colaboración", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)), request_body = NewComment,
    responses((status = 201, body = Data<Comment>), (status = 404, body = Problem)))]
pub async fn create(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(task_id): Path<Id>,
    Body(body): Body<NewComment>,
) -> ApiResult<(StatusCode, Json<Data<Comment>>)> {
    tenant.require(Permission::CommentCreate)?;
    let author = tenant.membership()?;
    let task = super::find(&state.db, &tenant, task_id).await?;
    let id = Id::new();
    sqlx::query(
        "INSERT INTO task_comments (id, task_id, author_membership_id, content) VALUES (?, ?, ?, ?)",
    )
    .bind(id)
    .bind(task_id)
    .bind(author)
    .bind(text("content", &body.content, 5000)?)
    .execute(&state.db)
    .await?;
    let data = sqlx::query_as(AssertSqlSafe(format!("{SELECT} WHERE c.id = ?")))
        .bind(id)
        .fetch_one(&state.db)
        .await?;
    super::announce(
        &state,
        &tenant,
        "task_comment",
        task_id,
        task.project_id,
        "created",
        &[],
    )
    .await;
    Ok((StatusCode::CREATED, Json(Data { data })))
}

/// Elimina un comentario propio, o cualquiera si administras la organización
#[utoipa::path(delete, path = "/tasks/{id}/comments/{comment_id}", tag = "colaboración", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("comment_id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub async fn remove(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path((task_id, id)): Path<(Id, Id)>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::TaskRead)?;
    let task = super::find(&state.db, &tenant, task_id).await?;
    let author: Id = sqlx::query_scalar(
        "SELECT author_membership_id FROM task_comments WHERE id = ? AND task_id = ?",
    )
    .bind(id)
    .bind(task_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("El comentario no existe.".into()))?;
    tenant.require_owner(author)?;
    sqlx::query("DELETE FROM task_comments WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await?;
    super::announce(
        &state,
        &tenant,
        "task_comment",
        task_id,
        task.project_id,
        "deleted",
        &[],
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}
