use std::collections::HashMap;

use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, MySql, MySqlPool, QueryBuilder};
use utoipa::ToSchema;

use super::client::RemoteCommit;
use crate::{
    access::{Permission, TenantContext},
    auth::CurrentUser,
    error::{ApiResult, AppError, Problem},
    http::{Body, Data, Path},
    id::Id,
    projects,
    state::AppState,
};

#[derive(Serialize, ToSchema, FromRow)]
pub struct Repository {
    pub id: Id,
    pub project_id: Id,
    #[schema(example = "empresa/panel")]
    pub full_name: String,
    /// Si cada commit sin tarea crea una.
    pub creates_tasks: bool,
}

#[derive(Serialize, ToSchema)]
pub struct AvailableRepository {
    pub full_name: String,
    pub private: bool,
    pub description: Option<String>,
    pub pushed_at: Option<DateTime<Utc>>,
    /// Proyecto al que ya está vinculado.
    pub linked_project_id: Option<Id>,
}

#[derive(Deserialize, ToSchema)]
pub struct LinkRepositories {
    /// Cada uno con el formato `dueño/repositorio`.
    full_names: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct Linked {
    pub linked: Vec<String>,
    /// Ya estaban vinculados a algún proyecto.
    pub skipped: Vec<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct RepositoryPatch {
    creates_tasks: bool,
}

fn full_name(value: &str) -> ApiResult<String> {
    let value = value.trim();
    let part = |part: &str| {
        !part.is_empty()
            && !part.chars().all(|c| c == '.')
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    };
    match value.split_once('/') {
        Some((owner, name)) if part(owner) && part(name) && value.len() <= 255 => Ok(value.into()),
        _ => Err(AppError::invalid(
            "Cada repositorio debe tener el formato dueño/repositorio.",
        )),
    }
}

/// Repositorio de un proyecto visible para la persona.
async fn find(db: &MySqlPool, tenant: &TenantContext, id: Id) -> ApiResult<Repository> {
    let repository: Repository = sqlx::query_as(
        "SELECT id, project_id, full_name, creates_tasks FROM repositories WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| AppError::NotFound("El repositorio no existe.".into()))?;
    projects::find(db, tenant, repository.project_id).await?;
    Ok(repository)
}

async fn of_project(db: &MySqlPool, project: Id) -> sqlx::Result<Vec<Repository>> {
    sqlx::query_as(
        "SELECT id, project_id, full_name, creates_tasks FROM repositories WHERE project_id = ? ORDER BY full_name",
    )
    .bind(project)
    .fetch_all(db)
    .await
}

/// Repositorios que el token de GitHub alcanza (solo administración de la plataforma)
#[utoipa::path(get, path = "/github/repositories", tag = "github", security(("keycloak" = [])),
    responses((status = 200, body = Data<Vec<AvailableRepository>>), (status = 403, body = Problem), (status = 502, body = Problem)))]
pub async fn available(
    State(state): State<AppState>,
    user: CurrentUser,
) -> ApiResult<Json<Data<Vec<AvailableRepository>>>> {
    user.require_platform_admin()?;
    let remote = state.github.repositories().await?;
    let linked: Vec<(String, Id)> =
        sqlx::query_as("SELECT LOWER(full_name), project_id FROM repositories")
            .fetch_all(&state.db)
            .await?;
    let linked: HashMap<String, Id> = linked.into_iter().collect();
    let data = remote
        .into_iter()
        .map(|repository| AvailableRepository {
            linked_project_id: linked.get(&repository.full_name.to_lowercase()).copied(),
            full_name: repository.full_name,
            private: repository.private,
            description: repository.description,
            pushed_at: repository.pushed_at,
        })
        .collect();
    Ok(Json(Data { data }))
}

/// Repositorios vinculados a un proyecto
#[utoipa::path(get, path = "/projects/{id}/repositories", tag = "github", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Data<Vec<Repository>>), (status = 404, body = Problem)))]
pub async fn list(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(project_id): Path<Id>,
) -> ApiResult<Json<Data<Vec<Repository>>>> {
    tenant.require(Permission::ProjectRead)?;
    projects::find(&state.db, &tenant, project_id).await?;
    let data = of_project(&state.db, project_id).await?;
    Ok(Json(Data { data }))
}

/// Vincula repositorios e importa su historial en segundo plano.
///
/// Solo la administración de la plataforma: el token de GitHub es común y
/// alcanza repositorios privados de todas las organizaciones.
#[utoipa::path(post, path = "/projects/{id}/repositories", tag = "github", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)), request_body = LinkRepositories,
    responses((status = 201, body = Data<Linked>), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub async fn link(
    State(state): State<AppState>,
    user: CurrentUser,
    tenant: TenantContext,
    Path(project_id): Path<Id>,
    Body(body): Body<LinkRepositories>,
) -> ApiResult<(StatusCode, Json<Data<Linked>>)> {
    user.require_platform_admin()?;
    projects::find(&state.db, &tenant, project_id).await?;
    if body.full_names.is_empty() || body.full_names.len() > 100 {
        return Err(AppError::invalid("Envía entre 1 y 100 repositorios."));
    }
    let names = body
        .full_names
        .iter()
        .map(|name| full_name(name))
        .collect::<ApiResult<Vec<_>>>()?;
    let mut data = Linked {
        linked: Vec::new(),
        skipped: Vec::new(),
    };
    let mut added = Vec::new();
    for name in names {
        let repository = Repository {
            id: Id::new(),
            project_id,
            full_name: name.clone(),
            creates_tasks: true,
        };
        let inserted = sqlx::query(
            "INSERT IGNORE INTO repositories (id, project_id, full_name, provider) VALUES (?, ?, ?, 'github')",
        )
        .bind(repository.id)
        .bind(project_id)
        .bind(&name)
        .execute(&state.db)
        .await?
        .rows_affected();
        if inserted == 0 {
            data.skipped.push(name);
        } else {
            data.linked.push(name);
            added.push(repository);
        }
    }
    import_in_background(state, tenant.staff_id, project_id, added);
    Ok((StatusCode::CREATED, Json(Data { data })))
}

/// Cambia si los commits del repositorio crean tareas
#[utoipa::path(patch, path = "/repositories/{id}", tag = "github", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)), request_body = RepositoryPatch,
    responses((status = 200, body = Data<Repository>), (status = 404, body = Problem)))]
pub async fn update(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
    Body(body): Body<RepositoryPatch>,
) -> ApiResult<Json<Data<Repository>>> {
    tenant.require(Permission::IntegrationManage)?;
    let mut data = find(&state.db, &tenant, id).await?;
    data.creates_tasks = body.creates_tasks;
    sqlx::query("UPDATE repositories SET creates_tasks = ? WHERE id = ?")
        .bind(data.creates_tasks)
        .bind(id)
        .execute(&state.db)
        .await?;
    Ok(Json(Data { data }))
}

/// Desvincula un repositorio y borra su historial importado; las tareas se conservan
#[utoipa::path(delete, path = "/repositories/{id}", tag = "github", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 204), (status = 404, body = Problem)))]
pub async fn unlink(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::IntegrationManage)?;
    find(&state.db, &tenant, id).await?;
    sqlx::query("DELETE FROM repositories WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Importa en segundo plano los commits que falten; al terminar emite `github_sync`
#[utoipa::path(post, path = "/projects/{id}/repositories/sync", tag = "github", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 202), (status = 404, body = Problem)))]
pub async fn sync(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(project_id): Path<Id>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::IntegrationManage)?;
    projects::find(&state.db, &tenant, project_id).await?;
    let repositories = of_project(&state.db, project_id).await?;
    import_in_background(state, tenant.staff_id, project_id, repositories);
    Ok(StatusCode::ACCEPTED)
}

/// Un historial largo tarda más que una petición: el resultado llega como aviso en vivo.
fn import_in_background(state: AppState, staff: Id, project: Id, repositories: Vec<Repository>) {
    if repositories.is_empty() {
        return;
    }
    tokio::spawn(async move {
        let (mut inserted, mut failed) = (0, Vec::new());
        for repository in &repositories {
            match import(&state, repository).await {
                Ok(count) => inserted += count,
                Err(error) => {
                    tracing::warn!(%error, repository = repository.full_name, "importación incompleta");
                    let detail = error.to_string();
                    failed.push(json!({ "repository": repository.full_name, "detail": detail }));
                }
            }
        }
        let payload = json!({ "project_id": project, "inserted": inserted, "failed": failed });
        state.realtime.staff(staff, "github_sync", payload).await;
    });
}

async fn import(state: &AppState, repository: &Repository) -> ApiResult<u64> {
    let mut inserted = 0;
    for page in 1.. {
        let (commits, last) = state.github.commits(&repository.full_name, page).await?;
        if !commits.is_empty() {
            inserted += store(&state.db, repository, commits).await?;
        }
        if last {
            break;
        }
    }
    Ok(inserted)
}

async fn store(
    db: &MySqlPool,
    repository: &Repository,
    commits: Vec<RemoteCommit>,
) -> sqlx::Result<u64> {
    let mut query = QueryBuilder::<MySql>::new(
        "INSERT IGNORE INTO github_push_events (repository_id, commit_id, repository, author, message, created_at) ",
    );
    query.push_values(commits, |mut row, remote| {
        let (name, date) = remote
            .commit
            .author
            .map_or((None, None), |author| (author.name, author.date));
        row.push_bind(repository.id)
            .push_bind(remote.sha)
            .push_bind(repository.full_name.clone())
            .push_bind(name.unwrap_or_default())
            .push_bind(remote.commit.message)
            .push_bind(date.unwrap_or_else(Utc::now));
    });
    Ok(query.build().execute(db).await?.rows_affected())
}

#[cfg(test)]
mod tests {
    use super::full_name;

    #[test]
    fn accepts_only_owner_and_repository() {
        assert_eq!(
            full_name(" yo/mi.panel-2 ").ok().as_deref(),
            Some("yo/mi.panel-2")
        );
        for bad in ["yo", "yo/", "/x", "a/b/c", "../x", "yo/..", "yo/x?y"] {
            assert!(full_name(bad).is_err(), "{bad}");
        }
    }
}
