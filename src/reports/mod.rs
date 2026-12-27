mod pdf;
mod tables;
mod xlsx;

use std::collections::HashMap;

use axum::{
    Json,
    extract::State,
    http::header,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, FromRow};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    access::{Permission, TenantContext},
    error::{ApiResult, AppError, Problem},
    http::{Data, Query},
    id::Id,
    preferences::Locale,
    projects::{self, VISIBLE},
    state::AppState,
    tasks::{Priority, TaskStatus, today},
    text_enum,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(summary))
        .routes(routes!(export))
}

text_enum! {
    pub enum Format {
        Xlsx => "xlsx",
        Pdf => "pdf",
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReportFilter {
    #[param(value_type = Option<Uuid>)]
    project_id: Option<Id>,
    /// Días hacia atrás para sumar horas: 30 si se omite, 365 como máximo.
    #[param(minimum = 1, maximum = 365)]
    days: Option<u16>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ExportOptions {
    format: Format,
    /// Idioma del archivo: español si se omite.
    lang: Option<Locale>,
}

#[derive(Default, Serialize, ToSchema)]
pub struct Progress {
    pub open: i64,
    pub done: i64,
}

impl Progress {
    fn add(&mut self, row: &Row) {
        match row.status {
            TaskStatus::Done => self.done += row.count,
            _ => self.open += row.count,
        }
    }

    pub fn total(&self) -> i64 {
        self.open + self.done
    }
}

#[derive(Serialize, ToSchema)]
pub struct StatusCount {
    pub status: TaskStatus,
    pub count: i64,
}

#[derive(Serialize, ToSchema)]
pub struct PriorityCount {
    pub priority: Priority,
    pub count: i64,
}

#[derive(Serialize, ToSchema)]
pub struct ProjectReport {
    pub id: Id,
    pub name: String,
    pub key_code: String,
    pub tasks: Progress,
    pub tracked_minutes: i64,
}

#[derive(Serialize, ToSchema)]
pub struct PersonReport {
    /// Nulo para las tareas sin asignar.
    pub membership_id: Option<Id>,
    pub name: Option<String>,
    pub tasks: Progress,
    pub tracked_minutes: i64,
}

#[derive(Serialize, ToSchema)]
pub struct Report {
    pub days: u16,
    /// Proyecto elegido; nulo si son todos los visibles.
    pub project_name: Option<String>,
    pub tasks: Progress,
    pub overdue: i64,
    pub tracked_minutes: i64,
    pub by_status: Vec<StatusCount>,
    pub by_priority: Vec<PriorityCount>,
    pub projects: Vec<ProjectReport>,
    pub people: Vec<PersonReport>,
}

#[derive(FromRow)]
struct Row {
    #[sqlx(try_from = "String")]
    status: TaskStatus,
    #[sqlx(try_from = "String")]
    priority: Priority,
    project_id: Id,
    name: String,
    key_code: String,
    membership_id: Option<Id>,
    person: Option<String>,
    count: i64,
    overdue: i64,
}

#[derive(FromRow)]
struct Hours {
    project_id: Id,
    name: String,
    key_code: String,
    membership_id: Option<Id>,
    person: Option<String>,
    minutes: i64,
}

fn project_entry<'a>(
    projects: &'a mut HashMap<Id, ProjectReport>,
    id: Id,
    name: &str,
    key_code: &str,
) -> &'a mut ProjectReport {
    projects.entry(id).or_insert_with(|| ProjectReport {
        id,
        name: name.to_owned(),
        key_code: key_code.to_owned(),
        tasks: Progress::default(),
        tracked_minutes: 0,
    })
}

fn person_entry<'a>(
    people: &'a mut HashMap<Option<Id>, PersonReport>,
    membership_id: Option<Id>,
    name: &Option<String>,
) -> &'a mut PersonReport {
    people.entry(membership_id).or_insert_with(|| PersonReport {
        membership_id,
        name: name.clone(),
        tasks: Progress::default(),
        tracked_minutes: 0,
    })
}

async fn build(
    state: &AppState,
    tenant: &TenantContext,
    filter: &ReportFilter,
) -> ApiResult<Report> {
    let days = filter.days.unwrap_or(30);
    if !(1..=365).contains(&days) {
        return Err(AppError::invalid("El periodo admite entre 1 y 365 días."));
    }
    let project_name = match filter.project_id {
        Some(id) => Some(projects::find(&state.db, tenant, id).await?.name),
        None => None,
    };
    let rows: Vec<Row> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT t.status, t.priority, p.id AS project_id, p.name, p.key_code, m.id AS membership_id,
                s.full_name AS person, COUNT(*) AS count,
                COUNT(IF(t.status <> 'DONE' AND t.due_date < ?, 1, NULL)) AS overdue
         FROM tasks t
         JOIN projects p ON p.id = t.project_id
         LEFT JOIN memberships m ON m.id = t.assigned_membership_id
         LEFT JOIN staff s ON s.id = m.staff_id
         WHERE t.deleted_at IS NULL AND {VISIBLE} AND (? IS NULL OR p.id = ?)
         GROUP BY t.status, t.priority, p.id, m.id"
    )))
    .bind(today())
    .bind(tenant.tenant_id)
    .bind(tenant.sees_all_projects())
    .bind(tenant.membership_id)
    .bind(filter.project_id)
    .bind(filter.project_id)
    .fetch_all(&state.db)
    .await?;
    let hours: Vec<Hours> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT p.id AS project_id, p.name, p.key_code, m.id AS membership_id, s.full_name AS person,
                CAST(SUM(TIMESTAMPDIFF(MINUTE, w.start_time, COALESCE(w.end_time, NOW()))) AS SIGNED) AS minutes
         FROM work_sessions w
         JOIN tasks t ON t.id = w.task_id AND t.deleted_at IS NULL
         JOIN projects p ON p.id = t.project_id
         LEFT JOIN memberships m ON m.id = w.operator_membership_id
         LEFT JOIN staff s ON s.id = m.staff_id
         WHERE {VISIBLE} AND (? IS NULL OR p.id = ?) AND w.start_time >= NOW() - INTERVAL ? DAY
         GROUP BY p.id, m.id"
    )))
    .bind(tenant.tenant_id)
    .bind(tenant.sees_all_projects())
    .bind(tenant.membership_id)
    .bind(filter.project_id)
    .bind(filter.project_id)
    .bind(days)
    .fetch_all(&state.db)
    .await?;

    let mut report = Report {
        days,
        project_name,
        tasks: Progress::default(),
        overdue: 0,
        tracked_minutes: 0,
        by_status: [
            TaskStatus::Backlog,
            TaskStatus::Todo,
            TaskStatus::InProgress,
            TaskStatus::Testing,
            TaskStatus::Done,
        ]
        .map(|status| StatusCount {
            status,
            count: rows
                .iter()
                .filter(|r| r.status == status)
                .map(|r| r.count)
                .sum(),
        })
        .into(),
        by_priority: [
            Priority::Critical,
            Priority::High,
            Priority::Medium,
            Priority::Low,
        ]
        .map(|priority| PriorityCount {
            priority,
            count: rows
                .iter()
                .filter(|r| r.priority == priority)
                .map(|r| r.count)
                .sum(),
        })
        .into(),
        projects: Vec::new(),
        people: Vec::new(),
    };
    let mut projects = HashMap::new();
    let mut people = HashMap::new();
    for row in &rows {
        report.tasks.add(row);
        report.overdue += row.overdue;
        project_entry(&mut projects, row.project_id, &row.name, &row.key_code)
            .tasks
            .add(row);
        person_entry(&mut people, row.membership_id, &row.person)
            .tasks
            .add(row);
    }
    for row in &hours {
        report.tracked_minutes += row.minutes;
        project_entry(&mut projects, row.project_id, &row.name, &row.key_code).tracked_minutes +=
            row.minutes;
        person_entry(&mut people, row.membership_id, &row.person).tracked_minutes += row.minutes;
    }
    report.projects = projects.into_values().collect();
    report
        .projects
        .sort_by(|a, b| (b.tasks.total(), &a.name).cmp(&(a.tasks.total(), &b.name)));
    report.people = people.into_values().collect();
    report
        .people
        .sort_by(|a, b| (b.tasks.open, &a.name).cmp(&(a.tasks.open, &b.name)));
    Ok(report)
}

/// Avance de tareas y horas registradas de los proyectos visibles
#[utoipa::path(get, path = "/reports/summary", tag = "reportes", security(("keycloak" = [])),
    params(ReportFilter, ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Data<Report>), (status = 403, body = Problem), (status = 404, body = Problem)))]
async fn summary(
    State(state): State<AppState>,
    tenant: TenantContext,
    Query(filter): Query<ReportFilter>,
) -> ApiResult<Json<Data<Report>>> {
    tenant.require(Permission::ReportRead)?;
    let data = build(&state, &tenant, &filter).await?;
    Ok(Json(Data { data }))
}

/// El mismo reporte como Excel o PDF
#[utoipa::path(get, path = "/reports/summary/export", tag = "reportes", security(("keycloak" = [])),
    params(ReportFilter, ExportOptions, ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, content_type = "application/octet-stream"), (status = 400, body = Problem),
              (status = 403, body = Problem), (status = 404, body = Problem)))]
async fn export(
    State(state): State<AppState>,
    tenant: TenantContext,
    Query(filter): Query<ReportFilter>,
    Query(options): Query<ExportOptions>,
) -> ApiResult<Response> {
    tenant.require(Permission::ReportRead)?;
    let report = build(&state, &tenant, &filter).await?;
    let document = tables::document(&report, options.lang.unwrap_or(Locale::Es));
    let (mime, bytes) = match options.format {
        Format::Xlsx => (
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            xlsx::render(&document).map_err(|e| AppError::Internal(e.into()))?,
        ),
        Format::Pdf => ("application/pdf", pdf::render(&document)),
    };
    let name = format!(
        "attachment; filename=\"worker-reporte-{}.{}\"",
        today(),
        options.format.as_str()
    );
    let headers = [
        (header::CONTENT_TYPE, mime.to_owned()),
        (header::CONTENT_DISPOSITION, name),
        (header::CACHE_CONTROL, "private, no-store".to_owned()),
    ];
    Ok((headers, bytes).into_response())
}
