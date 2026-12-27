use std::collections::{HashMap, HashSet};

use axum::{Json, extract::State, http::StatusCode};
use serde::Serialize;
use sqlx::MySqlPool;
use utoipa::ToSchema;

use super::{
    Task,
    history::{self, Change},
};
use crate::{
    access::{Permission, TenantContext},
    error::{ApiResult, AppError, Problem},
    http::{Data, Path},
    id::Id,
    state::AppState,
};

#[derive(Serialize, ToSchema)]
pub struct Dependencies {
    /// Tareas que deben terminar antes que esta.
    pub blocked_by: Vec<Task>,
    /// Tareas que esperan a esta.
    pub blocking: Vec<Task>,
}

/// ¿Bloquear `task` con `blocker` cerraría un círculo?
fn creates_cycle(edges: &HashMap<Id, Vec<Id>>, task: Id, blocker: Id) -> bool {
    let mut pending = vec![blocker];
    let mut seen = HashSet::new();
    while let Some(current) = pending.pop() {
        if current == task {
            return true;
        }
        if seen.insert(current) {
            pending.extend(edges.get(&current).into_iter().flatten());
        }
    }
    false
}

async fn load(db: &MySqlPool, tenant: &TenantContext, id: Id) -> ApiResult<Dependencies> {
    let mut blocked_by = super::select(tenant);
    blocked_by
        .push(
            " AND t.id IN (SELECT d.blocked_by_task_id FROM task_dependencies d WHERE d.task_id = ",
        )
        .push_bind(id)
        .push(") ORDER BY t.sequence_num");
    let mut blocking = super::select(tenant);
    blocking
        .push(
            " AND t.id IN (SELECT d.task_id FROM task_dependencies d WHERE d.blocked_by_task_id = ",
        )
        .push_bind(id)
        .push(") ORDER BY t.sequence_num");
    Ok(Dependencies {
        blocked_by: blocked_by.build_query_as().fetch_all(db).await?,
        blocking: blocking.build_query_as().fetch_all(db).await?,
    })
}

/// Qué bloquea a la tarea y a cuáles bloquea
#[utoipa::path(get, path = "/tasks/{id}/dependencies", tag = "tareas", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Data<Dependencies>), (status = 404, body = Problem)))]
pub async fn list(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
) -> ApiResult<Json<Data<Dependencies>>> {
    tenant.require(Permission::TaskRead)?;
    super::find(&state.db, &tenant, id).await?;
    let data = load(&state.db, &tenant, id).await?;
    Ok(Json(Data { data }))
}

/// Marca que `blocker_id` bloquea a la tarea; repetirlo no cambia nada
#[utoipa::path(put, path = "/tasks/{id}/dependencies/{blocker_id}", tag = "tareas", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("blocker_id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 204), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn add(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path((id, blocker_id)): Path<(Id, Id)>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::TaskUpdate)?;
    let task = super::find(&state.db, &tenant, id).await?;
    let blocker = super::find(&state.db, &tenant, blocker_id).await?;
    if task.project_id != blocker.project_id {
        return Err(AppError::invalid(
            "Solo se pueden enlazar tareas del mismo proyecto.",
        ));
    }
    let mut tx = state.db.begin().await?;
    // Dos enlaces simultáneos podrían formar un círculo entre ambos.
    sqlx::query("SELECT id FROM projects WHERE id = ? FOR UPDATE")
        .bind(task.project_id)
        .execute(&mut *tx)
        .await?;
    let rows: Vec<(Id, Id)> = sqlx::query_as(
        "SELECT d.task_id, d.blocked_by_task_id FROM task_dependencies d
         JOIN tasks t ON t.id = d.task_id AND t.deleted_at IS NULL
         JOIN tasks b ON b.id = d.blocked_by_task_id AND b.deleted_at IS NULL
         WHERE t.project_id = ?",
    )
    .bind(task.project_id)
    .fetch_all(&mut *tx)
    .await?;
    let mut edges: HashMap<Id, Vec<Id>> = HashMap::new();
    for (task, blocker) in rows {
        edges.entry(task).or_default().push(blocker);
    }
    if creates_cycle(&edges, id, blocker_id) {
        return Err(AppError::Conflict(
            "dependency_cycle",
            "Esa dependencia haría que las tareas se bloqueen entre sí.".into(),
        ));
    }
    let added = sqlx::query(
        "INSERT IGNORE INTO task_dependencies (task_id, blocked_by_task_id) VALUES (?, ?)",
    )
    .bind(id)
    .bind(blocker_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if added > 0 {
        let change = Change {
            new: Some(blocker.reference),
            ..Change::default()
        };
        history::record(&mut tx, &tenant.actor(), id, "DEPENDENCY_ADDED", change).await?;
    }
    tx.commit().await?;
    super::announce(
        &state,
        &tenant.actor(),
        "task_dependency",
        id,
        task.project_id,
        "created",
        &[],
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

/// Quita una dependencia
#[utoipa::path(delete, path = "/tasks/{id}/dependencies/{blocker_id}", tag = "tareas", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("blocker_id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 204), (status = 404, body = Problem)))]
pub async fn remove(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path((id, blocker_id)): Path<(Id, Id)>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::TaskUpdate)?;
    let task = super::find(&state.db, &tenant, id).await?;
    let blocker = super::find(&state.db, &tenant, blocker_id).await?;
    let mut tx = state.db.begin().await?;
    let removed =
        sqlx::query("DELETE FROM task_dependencies WHERE task_id = ? AND blocked_by_task_id = ?")
            .bind(id)
            .bind(blocker_id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
    if removed > 0 {
        let change = Change {
            old: Some(blocker.reference),
            ..Change::default()
        };
        history::record(&mut tx, &tenant.actor(), id, "DEPENDENCY_REMOVED", change).await?;
    }
    tx.commit().await?;
    super::announce(
        &state,
        &tenant.actor(),
        "task_dependency",
        id,
        task.project_id,
        "deleted",
        &[],
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_direct_and_indirect_cycles() {
        let [a, b, c, d] = [Id::new(), Id::new(), Id::new(), Id::new()];
        let edges = HashMap::from([(a, vec![b]), (b, vec![c])]);
        assert!(creates_cycle(&edges, a, a));
        assert!(creates_cycle(&edges, c, a));
        assert!(!creates_cycle(&edges, a, c));
        assert!(!creates_cycle(&edges, d, a));
    }
}
