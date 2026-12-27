use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{AssertSqlSafe, FromRow, MySqlPool};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    access::{Permission, TenantContext},
    auth::CurrentUser,
    error::{ApiResult, AppError, Problem},
    http::{Data, Path},
    id::Id,
    staff,
    state::AppState,
    tasks,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, start))
        .routes(routes!(active, stop))
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct WorkSession {
    pub id: Id,
    pub tenant_id: Id,
    pub task_id: Id,
    #[schema(example = "WEB-12")]
    pub task_reference: String,
    pub task_title: String,
    pub operator_membership_id: Id,
    pub operator_name: String,
    pub start_time: DateTime<Utc>,
    /// Vacío mientras la sesión sigue en marcha.
    pub end_time: Option<DateTime<Utc>>,
    pub duration_minutes: i64,
}

#[derive(Serialize, ToSchema)]
pub struct TaskTime {
    pub items: Vec<WorkSession>,
    pub total_minutes: i64,
}

const SELECT: &str = "SELECT w.id, t.tenant_id, w.task_id, CONCAT(p.key_code, '-', t.sequence_num) AS task_reference,
        t.title AS task_title, w.operator_membership_id, s.full_name AS operator_name, w.start_time, w.end_time,
        TIMESTAMPDIFF(MINUTE, w.start_time, COALESCE(w.end_time, NOW())) AS duration_minutes
     FROM work_sessions w
     JOIN tasks t ON t.id = w.task_id
     JOIN projects p ON p.id = t.project_id
     JOIN memberships m ON m.id = w.operator_membership_id
     JOIN staff s ON s.id = m.staff_id";

async fn staff_id(db: &MySqlPool, user: &CurrentUser) -> ApiResult<Id> {
    staff::find_by_subject(db, &user.subject)
        .await?
        .map(|staff| staff.id)
        .ok_or_else(|| AppError::NotFound("Tu usuario todavía no está registrado.".into()))
}

/// Tiempo registrado en una tarea
#[utoipa::path(get, path = "/tasks/{id}/work-sessions", tag = "tiempo", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Data<TaskTime>), (status = 404, body = Problem)))]
async fn list(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(task_id): Path<Id>,
) -> ApiResult<Json<Data<TaskTime>>> {
    tenant.require(Permission::TaskRead)?;
    tasks::find(&state.db, &tenant, task_id).await?;
    let items: Vec<WorkSession> = sqlx::query_as(AssertSqlSafe(format!(
        "{SELECT} WHERE w.task_id = ? ORDER BY w.start_time DESC, w.id DESC"
    )))
    .bind(task_id)
    .fetch_all(&state.db)
    .await?;
    let total_minutes = items.iter().map(|session| session.duration_minutes).sum();
    let data = TaskTime {
        items,
        total_minutes,
    };
    Ok(Json(Data { data }))
}

/// Empieza a trabajar en una tarea; si había otra en marcha, la detiene
#[utoipa::path(post, path = "/tasks/{id}/work-sessions", tag = "tiempo", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 201, body = Data<WorkSession>), (status = 404, body = Problem)))]
async fn start(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(task_id): Path<Id>,
) -> ApiResult<(StatusCode, Json<Data<WorkSession>>)> {
    tenant.require(Permission::TaskUpdate)?;
    let operator = tenant.membership()?;
    tasks::find(&state.db, &tenant, task_id).await?;
    let id = Id::new();
    let mut tx = state.db.begin().await?;
    // Con la persona bloqueada, dos inicios a la vez no dejan dos sesiones en marcha.
    sqlx::query("SELECT id FROM staff WHERE id = ? FOR UPDATE")
        .bind(tenant.staff_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(CLOSE_RUNNING)
        .bind(tenant.staff_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO work_sessions (id, task_id, operator_membership_id, start_time) VALUES (?, ?, ?, NOW())",
    )
    .bind(id)
    .bind(task_id)
    .bind(operator)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let data = sqlx::query_as(AssertSqlSafe(format!("{SELECT} WHERE w.id = ?")))
        .bind(id)
        .fetch_one(&state.db)
        .await?;
    Ok((StatusCode::CREATED, Json(Data { data })))
}

const CLOSE_RUNNING: &str =
    "UPDATE work_sessions w JOIN memberships m ON m.id = w.operator_membership_id
     SET w.end_time = NOW() WHERE m.staff_id = ? AND w.end_time IS NULL";

/// Mi sesión en marcha, en cualquiera de mis organizaciones; `null` si no hay
#[utoipa::path(get, path = "/me/work-session", tag = "tiempo", security(("keycloak" = [])),
    responses((status = 200, body = Data<Option<WorkSession>>)))]
async fn active(
    State(state): State<AppState>,
    user: CurrentUser,
) -> ApiResult<Json<Data<Option<WorkSession>>>> {
    let staff = staff_id(&state.db, &user).await?;
    let data = sqlx::query_as(AssertSqlSafe(format!(
        "{SELECT} WHERE m.staff_id = ? AND w.end_time IS NULL ORDER BY w.start_time DESC LIMIT 1"
    )))
    .bind(staff)
    .fetch_optional(&state.db)
    .await?;
    Ok(Json(Data { data }))
}

/// Detiene mi sesión en marcha
#[utoipa::path(delete, path = "/me/work-session", tag = "tiempo", security(("keycloak" = [])),
    responses((status = 204), (status = 404, body = Problem)))]
async fn stop(State(state): State<AppState>, user: CurrentUser) -> ApiResult<StatusCode> {
    let staff = staff_id(&state.db, &user).await?;
    let stopped = sqlx::query(CLOSE_RUNNING)
        .bind(staff)
        .execute(&state.db)
        .await?
        .rows_affected();
    if stopped == 0 {
        return Err(AppError::NotFound(
            "No tienes ninguna sesión en marcha.".into(),
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}
