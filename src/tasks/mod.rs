pub mod attachments;
pub mod comments;
pub mod dependencies;
pub mod history;

use axum::{
    Json,
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
};
use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{Executor, FromRow, MySql, MySqlPool, QueryBuilder, types::Json as JsonText};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{
    router::{OpenApiRouter, UtoipaMethodRouterExt},
    routes,
};

use crate::{
    access::{Actor, Permission, TenantContext},
    error::{ApiResult, AppError, Problem},
    http::{Body, Data, FORM_OVERHEAD, Page, Paging, Path, Query, nullable, text},
    id::Id,
    notifications::{self, Kind},
    projects,
    push::{Message, PushEvent},
    state::AppState,
    text_enum,
};
use history::Change;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(counts))
        .routes(routes!(get, update, remove))
        .routes(routes!(history::list))
        .routes(routes!(dependencies::list))
        .routes(routes!(dependencies::add, dependencies::remove))
        .routes(routes!(comments::list, comments::create))
        .routes(routes!(comments::remove))
        .routes(
            routes!(attachments::list, attachments::upload).layer(DefaultBodyLimit::max(
                attachments::MAX_BYTES + FORM_OVERHEAD,
            )),
        )
        .routes(routes!(attachments::download, attachments::remove))
}

text_enum! {
    pub enum TaskStatus {
        Backlog => "BACKLOG",
        Todo => "TODO",
        InProgress => "IN_PROGRESS",
        Testing => "TESTING",
        Done => "DONE",
    }
}

text_enum! {
    pub enum Priority {
        Low => "LOW",
        Medium => "MEDIUM",
        High => "HIGH",
        Critical => "CRITICAL",
    }
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct Task {
    pub id: Id,
    /// Clave del proyecto y número, como se cita en los commits.
    #[schema(example = "WEB-12")]
    pub reference: String,
    pub project_id: Id,
    pub project_name: String,
    pub parent_task_id: Option<Id>,
    pub milestone_id: Option<Id>,
    pub milestone_name: Option<String>,
    pub title: String,
    pub description: Option<String>,
    #[sqlx(try_from = "String")]
    pub status: TaskStatus,
    #[sqlx(try_from = "String")]
    pub priority: Priority,
    #[schema(value_type = Vec<String>)]
    pub labels: JsonText<Vec<String>>,
    pub due_date: Option<NaiveDate>,
    pub assigned_membership_id: Option<Id>,
    pub assignee_name: Option<String>,
    pub assignee_avatar_url: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Deserialize, ToSchema)]
pub struct NewTask {
    pub project_id: Id,
    pub title: String,
    pub description: Option<String>,
    pub status: Option<TaskStatus>,
    pub priority: Option<Priority>,
    pub assigned_membership_id: Option<Id>,
    /// Convierte la tarea en subtarea. Una subtarea no puede tener subtareas.
    pub parent_task_id: Option<Id>,
    pub milestone_id: Option<Id>,
    pub due_date: Option<NaiveDate>,
    #[serde(default)]
    pub labels: Vec<String>,
}

impl NewTask {
    pub fn titled(project_id: Id, title: String) -> Self {
        Self {
            project_id,
            title,
            description: None,
            status: None,
            priority: None,
            assigned_membership_id: None,
            parent_task_id: None,
            milestone_id: None,
            due_date: None,
            labels: Vec::new(),
        }
    }
}

/// Solo cambia lo que se envía; `null` borra el valor en los campos opcionales.
#[derive(Deserialize, ToSchema)]
pub struct TaskPatch {
    title: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    #[schema(value_type = Option<String>)]
    description: Option<Option<String>>,
    status: Option<TaskStatus>,
    priority: Option<Priority>,
    #[serde(default, deserialize_with = "nullable")]
    #[schema(value_type = Option<Uuid>)]
    assigned_membership_id: Option<Option<Id>>,
    #[serde(default, deserialize_with = "nullable")]
    #[schema(value_type = Option<Uuid>)]
    parent_task_id: Option<Option<Id>>,
    #[serde(default, deserialize_with = "nullable")]
    #[schema(value_type = Option<Uuid>)]
    milestone_id: Option<Option<Id>>,
    #[serde(default, deserialize_with = "nullable")]
    #[schema(value_type = Option<NaiveDate>)]
    due_date: Option<Option<NaiveDate>>,
    labels: Option<Vec<String>>,
}

#[derive(Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Mine,
    Overdue,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TaskFilter {
    #[param(value_type = Option<Uuid>)]
    project_id: Option<Id>,
    #[param(value_type = Option<Uuid>)]
    parent_task_id: Option<Id>,
    #[param(value_type = Option<Uuid>)]
    milestone_id: Option<Id>,
    /// Solo tareas sin hito.
    #[serde(default)]
    without_milestone: bool,
    #[param(inline)]
    status: Option<TaskStatus>,
    #[param(inline)]
    priority: Option<Priority>,
    label: Option<String>,
    /// Busca en el título y en la referencia.
    q: Option<String>,
    /// Solo mis tareas o solo las vencidas.
    #[param(inline)]
    scope: Option<Scope>,
}

#[derive(Serialize, ToSchema)]
pub struct TaskCounts {
    pub all: i64,
    pub mine: i64,
    pub overdue: i64,
}

/// Fecha de hoy en Bolivia.
pub fn today() -> NaiveDate {
    (Utc::now() - TimeDelta::hours(4)).date_naive()
}

/// El día laboral es el de Bolivia (UTC-4, sin horario de verano); la base trabaja en UTC.
const OVERDUE: &str = "t.status <> 'DONE' AND t.due_date < DATE(UTC_TIMESTAMP() - INTERVAL 4 HOUR)";

const COLUMNS: &str = "t.id, CONCAT(p.key_code, '-', t.sequence_num) AS reference, t.project_id, p.name AS project_name,
     t.parent_task_id, t.milestone_id, ms.name AS milestone_name, t.title, t.description, t.status, t.priority,
     t.labels, t.due_date, t.assigned_membership_id, s.full_name AS assignee_name,
     s.avatar_url AS assignee_avatar_url, t.created_at, t.updated_at";

fn from_tasks(columns: &str, tenant: Id) -> QueryBuilder<MySql> {
    let mut query = QueryBuilder::new("SELECT ");
    query
        .push(columns)
        .push(
            " FROM tasks t
             JOIN projects p ON p.id = t.project_id AND p.deleted_at IS NULL
             LEFT JOIN milestones ms ON ms.id = t.milestone_id
             LEFT JOIN memberships m ON m.id = t.assigned_membership_id
             LEFT JOIN staff s ON s.id = m.staff_id
             WHERE t.deleted_at IS NULL AND t.tenant_id = ",
        )
        .push_bind(tenant);
    query
}

/// Tareas que la persona puede ver: las de sus proyectos y las que tiene asignadas.
fn visible(columns: &str, tenant: &TenantContext) -> QueryBuilder<MySql> {
    let mut query = from_tasks(columns, tenant.tenant_id);
    if !tenant.sees_all_projects() {
        query
            .push(" AND (t.assigned_membership_id = ")
            .push_bind(tenant.membership_id)
            .push(" OR t.project_id IN (SELECT a.project_id FROM project_assignments a WHERE a.membership_id = ")
            .push_bind(tenant.membership_id)
            .push("))");
    }
    query
}

fn select(tenant: &TenantContext) -> QueryBuilder<MySql> {
    visible(COLUMNS, tenant)
}

fn apply(query: &mut QueryBuilder<MySql>, filter: &TaskFilter, tenant: &TenantContext) {
    for (column, value) in [
        ("t.project_id", filter.project_id),
        ("t.parent_task_id", filter.parent_task_id),
        ("t.milestone_id", filter.milestone_id),
    ] {
        if let Some(id) = value {
            query.push(format!(" AND {column} = ")).push_bind(id);
        }
    }
    if filter.without_milestone {
        query.push(" AND t.milestone_id IS NULL");
    }
    if let Some(status) = filter.status {
        query.push(" AND t.status = ").push_bind(status.as_str());
    }
    if let Some(priority) = filter.priority {
        query
            .push(" AND t.priority = ")
            .push_bind(priority.as_str());
    }
    if let Some(label) = &filter.label {
        query
            .push(" AND JSON_CONTAINS(t.labels, JSON_QUOTE(")
            .push_bind(label.trim().to_lowercase())
            .push("))");
    }
    if let Some(q) = filter.q.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
        let escaped = q
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("%{escaped}%");
        query
            .push(" AND (t.title LIKE ")
            .push_bind(pattern.clone())
            .push(" OR CONCAT(p.key_code, '-', t.sequence_num) LIKE ")
            .push_bind(pattern)
            .push(")");
    }
    if let Some(scope) = filter.scope {
        within(query, scope, tenant);
    }
}

fn within(query: &mut QueryBuilder<MySql>, scope: Scope, tenant: &TenantContext) {
    match scope {
        Scope::Mine => query
            .push(" AND t.assigned_membership_id = ")
            .push_bind(tenant.membership_id),
        Scope::Overdue => query.push(" AND ").push(OVERDUE),
    };
}

/// Tarea visible para la persona, o 404 sin revelar si existe.
pub async fn find<'e, E>(db: E, tenant: &TenantContext, id: Id) -> ApiResult<Task>
where
    E: Executor<'e, Database = MySql>,
{
    let mut query = select(tenant);
    query.push(" AND t.id = ").push_bind(id);
    query
        .build_query_as()
        .fetch_optional(db)
        .await?
        .ok_or_else(|| AppError::NotFound("La tarea no existe.".into()))
}

/// Tarea por su identificador, sin mirar quién la pide.
async fn fetch<'e, E>(db: E, tenant: Id, id: Id) -> sqlx::Result<Task>
where
    E: Executor<'e, Database = MySql>,
{
    let mut query = from_tasks(COLUMNS, tenant);
    query.push(" AND t.id = ").push_bind(id);
    query.build_query_as().fetch_one(db).await
}

/// Avisa a la organización de que algo cambió en una tarea.
pub async fn announce(
    state: &AppState,
    actor: &Actor,
    event: &str,
    task: Id,
    project: Id,
    action: &str,
    changes: &[&str],
) {
    let payload = json!({
        "task_id": task,
        "project_id": project,
        "action": action,
        "changes": changes,
        "actor_staff_id": actor.staff_id,
        "actor_name": actor.name,
    });
    state.realtime.tenant(actor.tenant_id, event, payload).await;
}

/// Avisa a la persona responsable de que recibió la tarea o de que cambió de estado.
async fn notify_assignee(state: &AppState, actor: &Actor, before: Option<&Task>, after: &Task) {
    let Some(assignee) = after.assigned_membership_id else {
        return;
    };
    let (kind, meta) = match before {
        Some(before) if before.assigned_membership_id == Some(assignee) => {
            if before.status == after.status {
                return;
            }
            let meta = json!({ "from": before.status, "to": after.status });
            (Kind::StatusChanged, meta)
        }
        _ => (Kind::Assigned, json!({})),
    };
    notifications::notify(state, actor, kind, after, &[assignee], meta).await;
}

/// Avisa a los teléfonos del equipo, salvo a quien lo hizo y a la persona
/// responsable, que recibe su propio aviso.
async fn push_to_team(state: &AppState, actor: &Actor, headline: &str, task: &Task) {
    let team: sqlx::Result<Vec<Id>> = async {
        let assignee: Option<Id> =
            sqlx::query_scalar("SELECT staff_id FROM memberships WHERE id = ?")
                .bind(task.assigned_membership_id)
                .fetch_optional(&state.db)
                .await?;
        let mut team = projects::audience(&state.db, task.project_id).await?;
        team.retain(|staff| Some(*staff) != actor.staff_id && Some(*staff) != assignee);
        Ok(team)
    }
    .await;
    match team {
        Ok(team) => {
            let message = Message {
                event: PushEvent::TaskTeam,
                title: format!("{headline}: {}", task.reference),
                body: format!("{} · {}", task.title, actor.name),
                data: json!({ "screen": "task", "task_id": task.id, "project_id": task.project_id }),
            };
            state.push.send(&state.db, team, message);
        }
        Err(error) => tracing::error!(%error, "no se pudo avisar al equipo"),
    }
}

pub fn description(value: Option<String>) -> ApiResult<Option<String>> {
    match value.filter(|v| !v.trim().is_empty()) {
        Some(value) => text("description", &value, 100_000).map(Some),
        None => Ok(None),
    }
}

/// Etiquetas en minúsculas, sin vacías ni repetidas.
pub fn labels(values: Vec<String>) -> ApiResult<Vec<String>> {
    let mut labels: Vec<String> = Vec::new();
    for value in values {
        let label = value.trim().to_lowercase();
        if label.chars().count() > 30 {
            return Err(AppError::invalid(
                "Cada etiqueta admite hasta 30 caracteres.",
            ));
        }
        if !label.is_empty() && !labels.contains(&label) {
            labels.push(label);
        }
    }
    if labels.len() > 10 {
        return Err(AppError::invalid("Una tarea admite hasta 10 etiquetas."));
    }
    Ok(labels)
}

async fn check_milestone(db: &MySqlPool, project: Id, milestone: Id) -> ApiResult<()> {
    let found: Option<i32> =
        sqlx::query_scalar("SELECT 1 FROM milestones WHERE id = ? AND project_id = ?")
            .bind(milestone)
            .bind(project)
            .fetch_optional(db)
            .await?;
    found
        .map(|_| ())
        .ok_or_else(|| AppError::invalid("El hito no pertenece al proyecto de la tarea."))
}

/// Un solo nivel de subtareas: la tarea superior no puede ser, a su vez, subtarea.
async fn check_parent(db: &MySqlPool, project: Id, parent: Id, task: Option<Id>) -> ApiResult<()> {
    let valid: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM tasks WHERE id = ? AND project_id = ? AND parent_task_id IS NULL AND deleted_at IS NULL",
    )
    .bind(parent)
    .bind(project)
    .fetch_optional(db)
    .await?;
    if valid.is_none() || task == Some(parent) {
        return Err(AppError::invalid(
            "La tarea superior debe ser otra tarea principal del mismo proyecto.",
        ));
    }
    let children: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM tasks WHERE parent_task_id = ? AND deleted_at IS NULL LIMIT 1",
    )
    .bind(task)
    .fetch_optional(db)
    .await?;
    if children.is_some() {
        return Err(AppError::invalid(
            "Una tarea con subtareas no puede convertirse en subtarea.",
        ));
    }
    Ok(())
}

/// Tareas visibles en la organización activa, las más nuevas primero
#[utoipa::path(get, path = "/tasks", tag = "tareas", security(("keycloak" = [])),
    params(Paging, TaskFilter, ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Page<Task>)))]
async fn list(
    State(state): State<AppState>,
    tenant: TenantContext,
    Query(paging): Query<Paging>,
    Query(filter): Query<TaskFilter>,
) -> ApiResult<Json<Page<Task>>> {
    tenant.require(Permission::TaskRead)?;
    let mut count = visible("COUNT(*)", &tenant);
    apply(&mut count, &filter, &tenant);
    let total = count.build_query_scalar().fetch_one(&state.db).await?;
    let mut query = select(&tenant);
    apply(&mut query, &filter, &tenant);
    query
        .push(" ORDER BY t.created_at DESC, t.id DESC LIMIT ")
        .push_bind(paging.limit())
        .push(" OFFSET ")
        .push_bind(paging.offset());
    let data = query.build_query_as().fetch_all(&state.db).await?;
    Ok(Json(Page {
        data,
        meta: paging.meta(total),
    }))
}

/// Cuántas tareas hay en total, mías y vencidas con los mismos filtros
#[utoipa::path(get, path = "/tasks/counts", tag = "tareas", security(("keycloak" = [])),
    params(TaskFilter, ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Data<TaskCounts>)))]
async fn counts(
    State(state): State<AppState>,
    tenant: TenantContext,
    Query(filter): Query<TaskFilter>,
) -> ApiResult<Json<Data<TaskCounts>>> {
    tenant.require(Permission::TaskRead)?;
    let count = async |scope| -> ApiResult<i64> {
        let mut query = visible("COUNT(*)", &tenant);
        apply(&mut query, &filter, &tenant);
        if let Some(scope) = scope {
            within(&mut query, scope, &tenant);
        }
        Ok(query.build_query_scalar().fetch_one(&state.db).await?)
    };
    let data = TaskCounts {
        all: count(None).await?,
        mine: count(Some(Scope::Mine)).await?,
        overdue: count(Some(Scope::Overdue)).await?,
    };
    Ok(Json(Data { data }))
}

/// Guarda una tarea ya validada, la anota en el historial y avisa.
pub async fn insert(state: &AppState, actor: &Actor, task: NewTask) -> ApiResult<Task> {
    let title = text("title", &task.title, 200)?;
    let description = description(task.description)?;
    let labels = labels(task.labels)?;

    let id = Id::new();
    let mut tx = state.db.begin().await?;
    let number = sqlx::query(
        "UPDATE projects SET last_task_number = LAST_INSERT_ID(last_task_number + 1) WHERE id = ?",
    )
    .bind(task.project_id)
    .execute(&mut *tx)
    .await?
    .last_insert_id();
    sqlx::query(
        "INSERT INTO tasks (id, tenant_id, project_id, sequence_num, title, description, status, priority,
                            assigned_membership_id, parent_task_id, milestone_id, due_date, labels)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(actor.tenant_id)
    .bind(task.project_id)
    .bind(number)
    .bind(title)
    .bind(description)
    .bind(task.status.unwrap_or(TaskStatus::Backlog).as_str())
    .bind(task.priority.unwrap_or(Priority::Medium).as_str())
    .bind(task.assigned_membership_id)
    .bind(task.parent_task_id)
    .bind(task.milestone_id)
    .bind(task.due_date)
    .bind(JsonText(labels))
    .execute(&mut *tx)
    .await?;
    history::record(&mut tx, actor, id, "CREATED", Change::default()).await?;
    let data = fetch(&mut *tx, actor.tenant_id, id).await?;
    tx.commit().await?;
    announce(
        state,
        actor,
        "task_updated",
        id,
        data.project_id,
        "created",
        &[],
    )
    .await;
    notify_assignee(state, actor, None, &data).await;
    Ok(data)
}

/// Marca como terminada la tarea que un commit dice cerrar; no hace nada si ya lo estaba.
pub async fn close_by_commit(
    state: &AppState,
    actor: &Actor,
    project: Id,
    number: i32,
    commit: &str,
    message: &str,
) -> ApiResult<()> {
    let mut tx = state.db.begin().await?;
    let id: Option<Id> = sqlx::query_scalar(
        "SELECT id FROM tasks WHERE project_id = ? AND sequence_num = ? AND status <> 'DONE'
         AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(project)
    .bind(number)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(id) = id else {
        return Ok(());
    };
    sqlx::query("UPDATE tasks SET status = 'DONE' WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let change = Change {
        field: Some("status"),
        new: Some(commit.chars().take(12).collect()),
        ..Change::default()
    };
    history::record(&mut tx, actor, id, "CLOSED_BY_COMMIT", change).await?;
    let task = fetch(&mut *tx, actor.tenant_id, id).await?;
    tx.commit().await?;
    announce(
        state,
        actor,
        "task_updated",
        id,
        project,
        "updated",
        &["status"],
    )
    .await;
    let assignee: Vec<Id> = task.assigned_membership_id.into_iter().collect();
    let meta = json!({ "commit_id": commit, "excerpt": message });
    notifications::notify(state, actor, Kind::ClosedByCommit, &task, &assignee, meta).await;
    Ok(())
}

/// Crea una tarea y le da el siguiente número de su proyecto
#[utoipa::path(post, path = "/tasks", tag = "tareas", security(("keycloak" = [])),
    params(("X-Tenant-Id" = Option<Uuid>, Header)), request_body = NewTask,
    responses((status = 201, body = Data<Task>), (status = 400, body = Problem), (status = 404, body = Problem)))]
async fn create(
    State(state): State<AppState>,
    tenant: TenantContext,
    Body(body): Body<NewTask>,
) -> ApiResult<(StatusCode, Json<Data<Task>>)> {
    tenant.require(Permission::TaskCreate)?;
    projects::find(&state.db, &tenant, body.project_id).await?;
    if let Some(member) = body.assigned_membership_id {
        projects::require_member(&state.db, tenant.tenant_id, member).await?;
    }
    if let Some(milestone) = body.milestone_id {
        check_milestone(&state.db, body.project_id, milestone).await?;
    }
    if let Some(parent) = body.parent_task_id {
        check_parent(&state.db, body.project_id, parent, None).await?;
    }
    let actor = tenant.actor();
    let data = insert(&state, &actor, body).await?;
    push_to_team(&state, &actor, "Nueva tarea", &data).await;
    Ok((StatusCode::CREATED, Json(Data { data })))
}

/// Una tarea
#[utoipa::path(get, path = "/tasks/{id}", tag = "tareas", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Data<Task>), (status = 404, body = Problem)))]
async fn get(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
) -> ApiResult<Json<Data<Task>>> {
    tenant.require(Permission::TaskRead)?;
    let data = find(&state.db, &tenant, id).await?;
    Ok(Json(Data { data }))
}

/// Edita una tarea y anota cada cambio en su historial
#[utoipa::path(patch, path = "/tasks/{id}", tag = "tareas", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)), request_body = TaskPatch,
    responses((status = 200, body = Data<Task>), (status = 400, body = Problem), (status = 404, body = Problem)))]
async fn update(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
    Body(body): Body<TaskPatch>,
) -> ApiResult<Json<Data<Task>>> {
    tenant.require(Permission::TaskUpdate)?;
    let actor = tenant.actor();
    let project_id = find(&state.db, &tenant, id).await?.project_id;
    if let Some(Some(member)) = body.assigned_membership_id {
        projects::require_member(&state.db, tenant.tenant_id, member).await?;
    }
    if let Some(Some(milestone)) = body.milestone_id {
        check_milestone(&state.db, project_id, milestone).await?;
    }
    if let Some(Some(parent)) = body.parent_task_id {
        check_parent(&state.db, project_id, parent, Some(id)).await?;
    }
    let title = body.title.map(|v| text("title", &v, 200)).transpose()?;
    let new_description = body.description.map(description).transpose()?;
    let new_labels = body.labels.map(labels).transpose()?;

    let mut tx = state.db.begin().await?;
    // Con la fila bloqueada, dos ediciones a la vez no se pisan ni falsean el historial.
    sqlx::query("SELECT id FROM tasks WHERE id = ? FOR UPDATE")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let before = find(&mut *tx, &tenant, id).await?;
    sqlx::query(
        "UPDATE tasks SET title = ?, description = ?, status = ?, priority = ?, assigned_membership_id = ?,
                parent_task_id = ?, milestone_id = ?, due_date = ?, labels = ? WHERE id = ?",
    )
    .bind(title.as_ref().unwrap_or(&before.title))
    .bind(new_description.as_ref().unwrap_or(&before.description))
    .bind(body.status.unwrap_or(before.status).as_str())
    .bind(body.priority.unwrap_or(before.priority).as_str())
    .bind(body.assigned_membership_id.unwrap_or(before.assigned_membership_id))
    .bind(body.parent_task_id.unwrap_or(before.parent_task_id))
    .bind(body.milestone_id.unwrap_or(before.milestone_id))
    .bind(body.due_date.unwrap_or(before.due_date))
    .bind(JsonText(new_labels.as_ref().unwrap_or(&before.labels)))
    .bind(id)
    .execute(&mut *tx)
    .await?;
    // Sin filtrar por visibilidad: quien se quita una tarea ajena a sus proyectos deja de verla.
    let data = fetch(&mut *tx, tenant.tenant_id, id).await?;
    let mut changed = Vec::new();
    for change in history::diff(&before, &data) {
        changed.extend(change.field);
        history::record(&mut tx, &actor, id, "FIELD", change).await?;
    }
    tx.commit().await?;
    if !changed.is_empty() {
        announce(
            &state,
            &actor,
            "task_updated",
            id,
            data.project_id,
            "updated",
            &changed,
        )
        .await;
    }
    notify_assignee(&state, &actor, Some(&before), &data).await;
    if before.status != data.status {
        let headline = match data.status {
            TaskStatus::Backlog => "Tarea en Backlog",
            TaskStatus::Todo => "Tarea por hacer",
            TaskStatus::InProgress => "Tarea en progreso",
            TaskStatus::Testing => "Tarea en pruebas",
            TaskStatus::Done => "Tarea completada",
        };
        push_to_team(&state, &actor, headline, &data).await;
    }
    Ok(Json(Data { data }))
}

/// Elimina una tarea y sus subtareas (se conservan en la base)
#[utoipa::path(delete, path = "/tasks/{id}", tag = "tareas", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 204), (status = 404, body = Problem)))]
async fn remove(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::TaskDelete)?;
    let actor = tenant.actor();
    let project = find(&state.db, &tenant, id).await?.project_id;
    let mut tx = state.db.begin().await?;
    let ids: Vec<Id> = sqlx::query_scalar(
        "SELECT id FROM tasks WHERE (id = ? OR parent_task_id = ?) AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(id)
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    for &task in &ids {
        sqlx::query("UPDATE tasks SET deleted_at = NOW() WHERE id = ?")
            .bind(task)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE work_sessions SET end_time = NOW() WHERE task_id = ? AND end_time IS NULL",
        )
        .bind(task)
        .execute(&mut *tx)
        .await?;
        history::record(&mut tx, &actor, task, "DELETED", Change::default()).await?;
    }
    tx.commit().await?;
    for task in ids {
        announce(
            &state,
            &actor,
            "task_updated",
            task,
            project,
            "deleted",
            &[],
        )
        .await;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::labels;

    #[test]
    fn labels_are_normalized_and_limited() {
        let raw = [" API ", "api", "", "Web"].map(String::from).to_vec();
        assert_eq!(labels(raw).ok(), Some(vec!["api".into(), "web".into()]));
        assert!(labels(vec!["x".repeat(31)]).is_err());
        assert!(labels((0..11).map(|n| n.to_string()).collect()).is_err());
    }
}
