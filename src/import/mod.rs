//! Importación de tareas desde Excel o CSV, con vista previa.

mod rows;

use std::collections::HashMap;

use axum::{
    Json,
    extract::{DefaultBodyLimit, State},
    http::header,
    response::{IntoResponse, Response},
};
use rust_xlsxwriter::{DataValidation, Format, Workbook, XlsxError};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{
    router::{OpenApiRouter, UtoipaMethodRouterExt},
    routes,
};

use crate::{
    access::{Permission, TenantContext},
    error::{ApiResult, AppError, Problem},
    http::{Data, FORM_OVERHEAD, Form, Path, Query, Upload},
    id::Id,
    projects,
    state::AppState,
    tasks::{self, NewTask},
};
use rows::{ImportRow, MAX_ROWS, fold};

const MAX_BYTES: usize = 5 * 1024 * 1024;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(import).layer(DefaultBodyLimit::max(MAX_BYTES + FORM_OVERHEAD)))
        .routes(routes!(template))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ImportOptions {
    /// En verdadero crea las filas válidas; si no, solo muestra qué pasaría.
    #[serde(default)]
    commit: bool,
}

#[derive(Serialize, ToSchema)]
pub struct ImportResult {
    pub created: usize,
    pub valid: usize,
    pub invalid: usize,
    pub rows: Vec<ImportRow>,
}

/// Busca por nombre; `None` como valor significa que hay varios iguales.
fn index(names: Vec<(String, Id)>) -> HashMap<String, Option<Id>> {
    let mut found = HashMap::new();
    for (name, id) in names {
        found
            .entry(fold(&name))
            .and_modify(|current| *current = None)
            .or_insert(Some(id));
    }
    found
}

async fn resolve(
    state: &AppState,
    tenant: Id,
    project: Id,
    rows: &mut [ImportRow],
) -> ApiResult<()> {
    let members: Vec<(String, String, Id)> = sqlx::query_as(
        "SELECT LOWER(s.email), s.full_name, m.id FROM memberships m JOIN staff s ON s.id = m.staff_id
         WHERE m.tenant_id = ? AND m.is_active = 1",
    )
    .bind(tenant)
    .fetch_all(&state.db)
    .await?;
    let milestones = sqlx::query_as("SELECT name, id FROM milestones WHERE project_id = ?")
        .bind(project)
        .fetch_all(&state.db)
        .await?;
    let milestones = index(milestones);
    let emails: HashMap<String, Id> = members
        .iter()
        .map(|(email, _, id)| (email.clone(), *id))
        .collect();
    let names = index(
        members
            .into_iter()
            .map(|(_, name, id)| (name, id))
            .collect(),
    );
    for row in rows {
        if let Some(who) = &row.assignee {
            let by_email = emails.get(&who.to_lowercase()).map(|id| Some(*id));
            match by_email.or_else(|| names.get(&fold(who)).copied()) {
                Some(Some(id)) => row.assigned_membership_id = Some(id),
                Some(None) => row
                    .errors
                    .push(format!("Hay varias personas llamadas {who}: usa su correo")),
                None => row
                    .errors
                    .push(format!("Persona no encontrada en la organización: {who}")),
            }
        }
        if let Some(name) = &row.milestone {
            match milestones.get(&fold(name)) {
                Some(Some(id)) => row.milestone_id = Some(*id),
                Some(None) => row.errors.push(format!("Hay varios hitos llamados {name}")),
                None => row.errors.push(format!("Hito no encontrado: {name}")),
            }
        }
    }
    Ok(())
}

/// Revisa un `.xlsx` o `.csv` y, con `commit=true`, crea las tareas de las filas válidas
#[utoipa::path(post, path = "/projects/{id}/tasks/import", tag = "importación", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ImportOptions, ("X-Tenant-Id" = Option<Uuid>, Header)),
    request_body(content = Upload, content_type = "multipart/form-data"),
    responses((status = 200, body = Data<ImportResult>), (status = 400, body = Problem), (status = 404, body = Problem),
              (status = 413, body = Problem)))]
async fn import(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(project): Path<Id>,
    Query(options): Query<ImportOptions>,
    form: Form,
) -> ApiResult<Json<Data<ImportResult>>> {
    tenant.require(Permission::TaskCreate)?;
    projects::find(&state.db, &tenant, project).await?;
    let file = form.file(MAX_BYTES).await?;
    // Descomprimir y leer ocupa el procesador: va fuera de los hilos que atienden peticiones.
    let mut rows = tokio::task::spawn_blocking(move || rows::parse(&file.name, &file.bytes))
        .await
        .map_err(|e| AppError::Internal(e.into()))??;
    resolve(&state, tenant.tenant_id, project, &mut rows).await?;

    let mut created = 0;
    if options.commit {
        let actor = tenant.actor();
        for row in rows.iter_mut().filter(|row| row.errors.is_empty()) {
            let task = NewTask {
                description: row.description.clone(),
                status: Some(row.status),
                priority: Some(row.priority),
                due_date: row.due_date,
                assigned_membership_id: row.assigned_membership_id,
                milestone_id: row.milestone_id,
                labels: row.labels.clone(),
                ..NewTask::titled(project, row.title.clone())
            };
            match tasks::insert(&state, &actor, task).await {
                Ok(_) => created += 1,
                Err(error) => {
                    tracing::error!(%error, line = row.line, "no se importó la fila");
                    row.errors.push("No se pudo crear la tarea".into());
                }
            }
        }
    }
    let valid = rows.iter().filter(|row| row.errors.is_empty()).count();
    let data = ImportResult {
        created,
        valid,
        invalid: rows.len() - valid,
        rows,
    };
    Ok(Json(Data { data }))
}

fn blank() -> Result<Vec<u8>, XlsxError> {
    const COLUMNS: [(&str, &str, u16); 8] = [
        ("Título", "Preparar la presentación", 36),
        ("Descripción", "Con los resultados del mes", 40),
        ("Prioridad", "Alta", 14),
        ("Estado", "Por hacer", 16),
        ("Fecha límite", "31/12/2026", 16),
        ("Asignado (email)", "", 28),
        ("Etiquetas", "ventas, reporte", 24),
        ("Hito", "", 20),
    ];
    let last = MAX_ROWS as u32;
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet.set_name("Tareas")?;
    let bold = Format::new().set_bold();
    for (column, (header, example, width)) in (0..).zip(COLUMNS) {
        sheet.write_with_format(0, column, header, &bold)?;
        sheet.write(1, column, example)?;
        sheet.set_column_width(column, width)?;
    }
    let priorities =
        DataValidation::new().allow_list_strings(&["Crítica", "Alta", "Media", "Baja"])?;
    let statuses = DataValidation::new().allow_list_strings(&[
        "Backlog",
        "Por hacer",
        "En progreso",
        "En pruebas",
        "Completado",
    ])?;
    sheet.add_data_validation(1, 2, last, 2, &priorities)?;
    sheet.add_data_validation(1, 3, last, 3, &statuses)?;
    sheet.set_freeze_panes(1, 0)?;
    book.save_to_buffer()
}

/// Excel de ejemplo con las columnas que se reconocen
#[utoipa::path(get, path = "/tasks/import/template", tag = "importación", security(("keycloak" = [])),
    params(("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, content_type = "application/octet-stream")))]
async fn template(tenant: TenantContext) -> ApiResult<Response> {
    tenant.require(Permission::TaskCreate)?;
    let bytes = blank().map_err(|e| AppError::Internal(e.into()))?;
    let headers = [
        (
            header::CONTENT_TYPE,
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        ),
        (
            header::CONTENT_DISPOSITION,
            "attachment; filename=\"worker-plantilla-tareas.xlsx\"",
        ),
    ];
    Ok((headers, bytes).into_response())
}
