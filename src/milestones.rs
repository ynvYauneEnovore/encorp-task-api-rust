use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{AssertSqlSafe, FromRow, MySqlPool};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    access::{Permission, TenantContext},
    error::{ApiResult, AppError, Problem},
    http::{Body, Data, Path, nullable, text},
    id::Id,
    projects,
    state::AppState,
    text_enum,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(update, remove))
}

text_enum! {
    pub enum MilestoneStatus {
        Open => "OPEN",
        Closed => "CLOSED",
    }
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct Milestone {
    pub id: Id,
    pub project_id: Id,
    pub name: String,
    pub description: Option<String>,
    pub start_date: Option<NaiveDate>,
    pub due_date: Option<NaiveDate>,
    #[sqlx(try_from = "String")]
    pub status: MilestoneStatus,
    pub total_tasks: i64,
    pub done_tasks: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Deserialize, ToSchema)]
pub struct NewMilestone {
    name: String,
    description: Option<String>,
    start_date: Option<NaiveDate>,
    due_date: Option<NaiveDate>,
}

#[derive(Deserialize, ToSchema)]
pub struct MilestonePatch {
    name: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    #[schema(value_type = Option<String>)]
    description: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    #[schema(value_type = Option<NaiveDate>)]
    start_date: Option<Option<NaiveDate>>,
    #[serde(default, deserialize_with = "nullable")]
    #[schema(value_type = Option<NaiveDate>)]
    due_date: Option<Option<NaiveDate>>,
    status: Option<MilestoneStatus>,
}

const SELECT: &str = "SELECT m.id, m.project_id, m.name, m.description, m.start_date, m.due_date, m.status, m.created_at,
        (SELECT COUNT(*) FROM tasks t WHERE t.milestone_id = m.id AND t.deleted_at IS NULL) AS total_tasks,
        (SELECT COUNT(*) FROM tasks t WHERE t.milestone_id = m.id AND t.deleted_at IS NULL AND t.status = 'DONE') AS done_tasks
     FROM milestones m";

/// El hito existe y su proyecto es visible para la persona.
async fn find(db: &MySqlPool, tenant: &TenantContext, id: Id) -> ApiResult<Milestone> {
    let milestone: Milestone = sqlx::query_as(AssertSqlSafe(format!(
        "{SELECT} WHERE m.id = ? AND m.tenant_id = ?"
    )))
    .bind(id)
    .bind(tenant.tenant_id)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| AppError::NotFound("El hito no existe.".into()))?;
    projects::find(db, tenant, milestone.project_id).await?;
    Ok(milestone)
}

async fn announce(state: &AppState, tenant: &TenantContext, id: Id, project: Id, action: &str) {
    let payload = json!({ "milestone_id": id, "project_id": project, "action": action });
    state
        .realtime
        .tenant(tenant.tenant_id, "milestone_updated", payload)
        .await;
}

fn description(value: Option<String>) -> ApiResult<Option<String>> {
    match value.filter(|v| !v.trim().is_empty()) {
        Some(value) => text("description", &value, 5000).map(Some),
        None => Ok(None),
    }
}

fn check_dates(start: Option<NaiveDate>, due: Option<NaiveDate>) -> ApiResult<()> {
    match (start, due) {
        (Some(start), Some(due)) if due < start => Err(AppError::invalid(
            "La fecha límite no puede ser anterior a la de inicio.",
        )),
        _ => Ok(()),
    }
}

/// Hitos de un proyecto con su avance
#[utoipa::path(get, path = "/projects/{id}/milestones", tag = "hitos", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Data<Vec<Milestone>>), (status = 404, body = Problem)))]
async fn list(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(project_id): Path<Id>,
) -> ApiResult<Json<Data<Vec<Milestone>>>> {
    tenant.require(Permission::ProjectRead)?;
    projects::find(&state.db, &tenant, project_id).await?;
    let data = sqlx::query_as(AssertSqlSafe(format!(
        "{SELECT} WHERE m.project_id = ?
         ORDER BY m.status = 'CLOSED', m.due_date IS NULL, m.due_date, m.created_at, m.id"
    )))
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(Data { data }))
}

/// Crea un hito
#[utoipa::path(post, path = "/projects/{id}/milestones", tag = "hitos", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)), request_body = NewMilestone,
    responses((status = 201, body = Data<Milestone>), (status = 404, body = Problem)))]
async fn create(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(project_id): Path<Id>,
    Body(body): Body<NewMilestone>,
) -> ApiResult<(StatusCode, Json<Data<Milestone>>)> {
    tenant.require(Permission::ProjectUpdate)?;
    projects::find(&state.db, &tenant, project_id).await?;
    check_dates(body.start_date, body.due_date)?;
    let id = Id::new();
    sqlx::query(
        "INSERT INTO milestones (id, tenant_id, project_id, name, description, start_date, due_date)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(tenant.tenant_id)
    .bind(project_id)
    .bind(text("name", &body.name, 120)?)
    .bind(description(body.description)?)
    .bind(body.start_date)
    .bind(body.due_date)
    .execute(&state.db)
    .await?;
    let data = find(&state.db, &tenant, id).await?;
    announce(&state, &tenant, id, project_id, "created").await;
    Ok((StatusCode::CREATED, Json(Data { data })))
}

/// Edita un hito; enviar `null` borra una fecha o la descripción
#[utoipa::path(patch, path = "/milestones/{id}", tag = "hitos", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)), request_body = MilestonePatch,
    responses((status = 200, body = Data<Milestone>), (status = 404, body = Problem)))]
async fn update(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
    Body(body): Body<MilestonePatch>,
) -> ApiResult<Json<Data<Milestone>>> {
    tenant.require(Permission::ProjectUpdate)?;
    let current = find(&state.db, &tenant, id).await?;
    let start = body.start_date.unwrap_or(current.start_date);
    let due = body.due_date.unwrap_or(current.due_date);
    check_dates(start, due)?;
    sqlx::query(
        "UPDATE milestones SET name = ?, description = ?, start_date = ?, due_date = ?, status = ? WHERE id = ?",
    )
    .bind(text("name", body.name.as_ref().unwrap_or(&current.name), 120)?)
    .bind(description(body.description.unwrap_or(current.description))?)
    .bind(start)
    .bind(due)
    .bind(body.status.unwrap_or(current.status).as_str())
    .bind(id)
    .execute(&state.db)
    .await?;
    let data = find(&state.db, &tenant, id).await?;
    announce(&state, &tenant, id, data.project_id, "updated").await;
    Ok(Json(Data { data }))
}

/// Elimina un hito; sus tareas quedan sin hito
#[utoipa::path(delete, path = "/milestones/{id}", tag = "hitos", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 204), (status = 404, body = Problem)))]
async fn remove(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::ProjectUpdate)?;
    let project = find(&state.db, &tenant, id).await?.project_id;
    sqlx::query("DELETE FROM milestones WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await?;
    announce(&state, &tenant, id, project, "deleted").await;
    Ok(StatusCode::NO_CONTENT)
}
