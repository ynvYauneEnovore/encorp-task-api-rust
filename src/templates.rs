//! Plantillas de tareas, que también pueden repetirse solas.

use std::time::Duration;

use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Datelike, Days, Months, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, FromRow, MySqlPool, types::Json as JsonText};
use tokio::time::{MissedTickBehavior, interval};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    access::{Actor, Permission, TenantContext},
    error::{ApiResult, AppError, Problem},
    http::{Body, Data, Path, text},
    id::Id,
    projects,
    state::AppState,
    tasks::{self, NewTask, Priority, Task, TaskStatus},
    text_enum,
};

const CHECK_EVERY: Duration = Duration::from_secs(15 * 60);

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(update, remove))
        .routes(routes!(run))
}

text_enum! {
    pub enum Recurrence {
        None => "NONE",
        Daily => "DAILY",
        Weekly => "WEEKLY",
        Monthly => "MONTHLY",
    }
}

impl Recurrence {
    /// Primera repetición en `day` o después. Siempre se cuenta desde el inicio:
    /// una mensual que empieza el 31 vuelve al 31 después de un mes corto.
    fn next(self, start: NaiveDate, day: NaiveDate) -> Option<NaiveDate> {
        if self == Self::None || day <= start {
            return (self != Self::None).then_some(start);
        }
        let elapsed = (day - start).num_days().unsigned_abs();
        match self {
            Self::None => None,
            Self::Daily => Some(day),
            Self::Weekly => start.checked_add_days(Days::new(elapsed.div_ceil(7) * 7)),
            Self::Monthly => {
                let months =
                    (day.year() - start.year()) * 12 + day.month0() as i32 - start.month0() as i32;
                let months = months.unsigned_abs();
                [months, months + 1]
                    .into_iter()
                    .filter_map(|count| start.checked_add_months(Months::new(count)))
                    .find(|date| *date >= day)
            }
        }
    }
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct Template {
    pub id: Id,
    pub project_id: Id,
    pub name: String,
    pub title: String,
    pub description: Option<String>,
    #[sqlx(try_from = "String")]
    pub priority: Priority,
    #[sqlx(json(nullable))]
    #[schema(value_type = Vec<String>)]
    pub labels: Option<Vec<String>>,
    /// Subtareas que se crean con cada tarea.
    #[sqlx(json(nullable))]
    #[schema(value_type = Vec<String>)]
    pub checklist: Option<Vec<String>>,
    pub assigned_membership_id: Option<Id>,
    /// Días entre la creación y la fecha límite.
    pub due_in_days: Option<i32>,
    #[sqlx(try_from = "String")]
    pub recurrence: Recurrence,
    pub starts_on: Option<NaiveDate>,
    pub next_run: Option<NaiveDate>,
    pub last_run: Option<NaiveDate>,
    pub active: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Deserialize, ToSchema)]
pub struct NewTemplate {
    #[schema(example = "Lista de despliegue")]
    name: String,
    title: String,
    description: Option<String>,
    priority: Option<Priority>,
    #[serde(default)]
    labels: Vec<String>,
    #[serde(default)]
    checklist: Vec<String>,
    assigned_membership_id: Option<Id>,
    #[schema(minimum = 0, maximum = 365)]
    due_in_days: Option<i32>,
    recurrence: Option<Recurrence>,
    /// Primera repetición; si falta, hoy.
    starts_on: Option<NaiveDate>,
    /// En falso, no se repite hasta volver a activarla.
    active: Option<bool>,
}

const SELECT: &str = "SELECT id, project_id, name, title, description, priority, labels, checklist,
     assigned_membership_id, due_in_days, recurrence, starts_on, next_run, last_run, active, created_at, updated_at
     FROM task_templates";

/// Plantilla de un proyecto visible para la persona.
async fn find(db: &MySqlPool, tenant: &TenantContext, id: Id) -> ApiResult<Template> {
    let template: Template = sqlx::query_as(AssertSqlSafe(format!("{SELECT} WHERE id = ?")))
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| AppError::NotFound("La plantilla no existe.".into()))?;
    projects::find(db, tenant, template.project_id).await?;
    Ok(template)
}

/// Valida la plantilla y la guarda completa, con su próxima repetición calculada.
async fn save(
    db: &MySqlPool,
    tenant: &TenantContext,
    id: Id,
    project: Id,
    last_run: Option<NaiveDate>,
    body: NewTemplate,
) -> ApiResult<()> {
    if let Some(member) = body.assigned_membership_id {
        projects::require_member(db, tenant.tenant_id, member).await?;
    }
    if body
        .due_in_days
        .is_some_and(|days| !(0..=365).contains(&days))
    {
        return Err(AppError::invalid(
            "La fecha límite admite entre 0 y 365 días.",
        ));
    }
    if body.checklist.len() > 30 {
        return Err(AppError::invalid(
            "Una plantilla admite hasta 30 subtareas.",
        ));
    }
    let checklist = body
        .checklist
        .iter()
        .map(|item| text("checklist", item, 200))
        .collect::<ApiResult<Vec<_>>>()?;
    let today = tasks::today();
    let recurrence = body.recurrence.unwrap_or(Recurrence::None);
    let active = body.active.unwrap_or(true);
    let starts_on = (recurrence != Recurrence::None).then(|| body.starts_on.unwrap_or(today));
    // Si la de hoy ya se creó, editar la plantilla no la repite.
    let from = match last_run {
        Some(last) if last >= today => last + Days::new(1),
        _ => today,
    };
    let next_run = starts_on
        .filter(|_| active)
        .and_then(|start| recurrence.next(start, from));
    sqlx::query(
        "INSERT INTO task_templates (id, tenant_id, project_id, name, title, description, priority, labels, checklist,
                                     assigned_membership_id, due_in_days, recurrence, starts_on, next_run, active)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE name = VALUES(name), title = VALUES(title), description = VALUES(description),
           priority = VALUES(priority), labels = VALUES(labels), checklist = VALUES(checklist),
           assigned_membership_id = VALUES(assigned_membership_id), due_in_days = VALUES(due_in_days),
           recurrence = VALUES(recurrence), starts_on = VALUES(starts_on), next_run = VALUES(next_run),
           active = VALUES(active)",
    )
    .bind(id)
    .bind(tenant.tenant_id)
    .bind(project)
    .bind(text("name", &body.name, 120)?)
    .bind(text("title", &body.title, 200)?)
    .bind(tasks::description(body.description)?)
    .bind(body.priority.unwrap_or(Priority::Medium).as_str())
    .bind(JsonText(tasks::labels(body.labels)?))
    .bind(JsonText(checklist))
    .bind(body.assigned_membership_id)
    .bind(body.due_in_days)
    .bind(recurrence.as_str())
    .bind(starts_on)
    .bind(next_run)
    .bind(active)
    .execute(db)
    .await?;
    Ok(())
}

/// Crea la tarea de la plantilla con sus subtareas.
async fn instantiate(state: &AppState, actor: &Actor, template: Template) -> ApiResult<Task> {
    // La persona pudo dejar la organización después de guardarse la plantilla.
    let assignee: Option<Id> =
        sqlx::query_scalar("SELECT id FROM memberships WHERE id = ? AND is_active = 1")
            .bind(template.assigned_membership_id)
            .fetch_optional(&state.db)
            .await?;
    let due = template
        .due_in_days
        .map(|days| tasks::today() + Days::new(days.unsigned_abs().into()));
    let task = NewTask {
        description: template.description,
        status: Some(TaskStatus::Todo),
        priority: Some(template.priority),
        assigned_membership_id: assignee,
        due_date: due,
        labels: template.labels.unwrap_or_default(),
        ..NewTask::titled(template.project_id, template.title)
    };
    let task = tasks::insert(state, actor, task).await?;
    for item in template.checklist.unwrap_or_default() {
        let subtask = NewTask {
            status: Some(TaskStatus::Todo),
            priority: Some(template.priority),
            parent_task_id: Some(task.id),
            ..NewTask::titled(template.project_id, item)
        };
        tasks::insert(state, actor, subtask).await?;
    }
    Ok(task)
}

/// Crea las tareas recurrentes que tocan y devuelve cuántas creó. Si el servidor
/// estuvo apagado varios días, crea una sola y sigue con la próxima fecha.
pub async fn run_due(state: &AppState) -> ApiResult<usize> {
    let today = tasks::today();
    let due: Vec<(Id, Id)> = sqlx::query_as(
        "SELECT x.id, x.tenant_id FROM task_templates x
         JOIN projects p ON p.id = x.project_id AND p.deleted_at IS NULL AND p.status = 'ACTIVE'
         WHERE x.active = 1 AND x.next_run <= ?",
    )
    .bind(today)
    .fetch_all(&state.db)
    .await?;
    let mut created = 0;
    for (id, tenant_id) in due {
        let template: Template = sqlx::query_as(AssertSqlSafe(format!("{SELECT} WHERE id = ?")))
            .bind(id)
            .fetch_one(&state.db)
            .await?;
        let next = template
            .starts_on
            .and_then(|start| template.recurrence.next(start, today + Days::new(1)));
        // Quien cambia la fecha se queda con el turno, así no se crea dos veces.
        let claimed = sqlx::query(
            "UPDATE task_templates SET next_run = ?, last_run = ? WHERE id = ? AND next_run <= ? AND active = 1",
        )
        .bind(next)
        .bind(today)
        .bind(id)
        .bind(today)
        .execute(&state.db)
        .await?
        .rows_affected();
        if claimed == 0 {
            continue;
        }
        let actor = Actor {
            tenant_id,
            staff_id: None,
            name: "WORKER".into(),
        };
        match instantiate(state, &actor, template).await {
            Ok(_) => created += 1,
            Err(error) => {
                tracing::error!(%error, template = %id.0, "no se creó la tarea recurrente")
            }
        }
    }
    Ok(created)
}

/// Revisa las recurrentes al arrancar y luego cada 15 minutos.
pub fn schedule(state: AppState) {
    tokio::spawn(async move {
        let mut ticks = interval(CHECK_EVERY);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            match run_due(&state).await {
                Ok(0) => {}
                Ok(created) => tracing::info!(created, "tareas recurrentes creadas"),
                Err(error) => {
                    tracing::error!(%error, "no se pudieron revisar las tareas recurrentes")
                }
            }
        }
    });
}

/// Plantillas de un proyecto
#[utoipa::path(get, path = "/projects/{id}/templates", tag = "plantillas", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Data<Vec<Template>>), (status = 404, body = Problem)))]
async fn list(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(project): Path<Id>,
) -> ApiResult<Json<Data<Vec<Template>>>> {
    tenant.require(Permission::TaskRead)?;
    projects::find(&state.db, &tenant, project).await?;
    let data = sqlx::query_as(AssertSqlSafe(format!(
        "{SELECT} WHERE project_id = ? ORDER BY name, id"
    )))
    .bind(project)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(Data { data }))
}

/// Crea una plantilla; con `recurrence` se repite sola
#[utoipa::path(post, path = "/projects/{id}/templates", tag = "plantillas", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)), request_body = NewTemplate,
    responses((status = 201, body = Data<Template>), (status = 400, body = Problem), (status = 404, body = Problem)))]
async fn create(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(project): Path<Id>,
    Body(body): Body<NewTemplate>,
) -> ApiResult<(StatusCode, Json<Data<Template>>)> {
    tenant.require(Permission::ProjectUpdate)?;
    projects::find(&state.db, &tenant, project).await?;
    let id = Id::new();
    save(&state.db, &tenant, id, project, None, body).await?;
    let data = find(&state.db, &tenant, id).await?;
    Ok((StatusCode::CREATED, Json(Data { data })))
}

/// Reemplaza una plantilla
#[utoipa::path(put, path = "/templates/{id}", tag = "plantillas", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)), request_body = NewTemplate,
    responses((status = 200, body = Data<Template>), (status = 400, body = Problem), (status = 404, body = Problem)))]
async fn update(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
    Body(body): Body<NewTemplate>,
) -> ApiResult<Json<Data<Template>>> {
    tenant.require(Permission::ProjectUpdate)?;
    let current = find(&state.db, &tenant, id).await?;
    save(
        &state.db,
        &tenant,
        id,
        current.project_id,
        current.last_run,
        body,
    )
    .await?;
    let data = find(&state.db, &tenant, id).await?;
    Ok(Json(Data { data }))
}

/// Elimina una plantilla; las tareas que creó se conservan
#[utoipa::path(delete, path = "/templates/{id}", tag = "plantillas", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 204), (status = 404, body = Problem)))]
async fn remove(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::ProjectUpdate)?;
    find(&state.db, &tenant, id).await?;
    sqlx::query("DELETE FROM task_templates WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Crea ahora una tarea a partir de la plantilla, sin cambiar su repetición
#[utoipa::path(post, path = "/templates/{id}/run", tag = "plantillas", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 201, body = Data<Task>), (status = 404, body = Problem)))]
async fn run(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
) -> ApiResult<(StatusCode, Json<Data<Task>>)> {
    tenant.require(Permission::TaskCreate)?;
    let template = find(&state.db, &tenant, id).await?;
    let data = instantiate(&state, &tenant.actor(), template).await?;
    Ok((StatusCode::CREATED, Json(Data { data })))
}

#[cfg(test)]
mod tests {
    use super::Recurrence::{self, *};

    #[test]
    fn finds_the_next_date() {
        let next = |recurrence: Recurrence, start: &str, day: &str| {
            let date = recurrence.next(start.parse().unwrap(), day.parse().unwrap());
            date.map(|date| date.to_string()).unwrap_or_default()
        };
        assert_eq!(next(None, "2026-01-01", "2026-01-05"), "");
        assert_eq!(next(Daily, "2026-01-10", "2026-01-05"), "2026-01-10");
        assert_eq!(next(Daily, "2026-01-01", "2026-01-05"), "2026-01-05");
        assert_eq!(next(Weekly, "2026-01-01", "2026-01-08"), "2026-01-08");
        assert_eq!(next(Weekly, "2026-01-01", "2026-01-09"), "2026-01-15");
        assert_eq!(next(Monthly, "2026-01-31", "2026-02-01"), "2026-02-28");
        assert_eq!(next(Monthly, "2026-01-31", "2026-03-01"), "2026-03-31");
        assert_eq!(next(Monthly, "2025-11-15", "2026-01-16"), "2026-02-15");
    }
}
