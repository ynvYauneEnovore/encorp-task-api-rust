//! Autores, categorías y etiquetas del blog.

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, FromRow};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use super::{optional, slug};
use crate::{
    access::{Permission, TenantContext},
    error::{ApiResult, AppError, Problem},
    http::{Body, Data, Path, text},
    id::Id,
    state::AppState,
    text_enum,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(authors, create_author))
        .routes(routes!(update_author, remove_author))
        .routes(routes!(terms, create_term))
        .routes(routes!(update_term, remove_term))
}

text_enum! {
    pub enum Taxonomy {
        Categories => "categories",
        Tags => "tags",
    }
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct Author {
    pub id: Id,
    pub staff_id: Option<Id>,
    pub name: String,
    pub slug: String,
    pub role_title: Option<String>,
    pub bio: Option<String>,
    pub avatar_url: Option<String>,
    pub posts: i64,
}

#[derive(Deserialize, ToSchema)]
pub struct AuthorInput {
    /// Persona del equipo a la que corresponde. Sin foto propia se usa la suya.
    staff_id: Option<Id>,
    name: String,
    slug: String,
    role_title: Option<String>,
    bio: Option<String>,
    #[schema(example = "https://example.com/foto.jpg")]
    avatar_url: Option<String>,
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct TermRow {
    pub id: Id,
    pub slug: String,
    pub name: String,
    pub posts: i64,
}

#[derive(Serialize, ToSchema)]
pub struct Term {
    pub id: Id,
    pub slug: String,
    pub name: String,
}

#[derive(Deserialize, ToSchema)]
pub struct TermInput {
    slug: String,
    name: String,
}

const AUTHOR: &str = "SELECT a.id, a.staff_id, a.name, a.slug, a.role_title, a.bio, a.avatar_url,
        (SELECT COUNT(*) FROM web_posts p WHERE p.author_id = a.id) AS posts
     FROM web_authors a";

async fn author(state: &AppState, tenant: &TenantContext, id: Id) -> ApiResult<Author> {
    sqlx::query_as(AssertSqlSafe(format!(
        "{AUTHOR} WHERE a.id = ? AND a.tenant_id = ?"
    )))
    .bind(id)
    .bind(tenant.tenant_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("El autor no existe.".into()))
}

/// Autores del blog
#[utoipa::path(get, path = "/web/authors", tag = "web", security(("keycloak" = [])),
    params(("X-Tenant-Id" = Option<Uuid>, Header)), responses((status = 200, body = Data<Vec<Author>>)))]
async fn authors(
    State(state): State<AppState>,
    tenant: TenantContext,
) -> ApiResult<Json<Data<Vec<Author>>>> {
    tenant.require(Permission::WebRead)?;
    let data = sqlx::query_as(AssertSqlSafe(format!(
        "{AUTHOR} WHERE a.tenant_id = ? ORDER BY a.name, a.id"
    )))
    .bind(tenant.tenant_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(Data { data }))
}

/// Crea o cambia un autor: las dos consultas reciben los mismos valores en el mismo orden.
async fn save_author(
    state: &AppState,
    tenant: &TenantContext,
    sql: &'static str,
    id: Id,
    input: &AuthorInput,
) -> ApiResult<Author> {
    if let Some(staff) = input.staff_id {
        let member: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM memberships WHERE staff_id = ? AND tenant_id = ?)",
        )
        .bind(staff)
        .bind(tenant.tenant_id)
        .fetch_one(&state.db)
        .await?;
        if !member {
            return Err(AppError::invalid(
                "Esa persona no pertenece a la organización.",
            ));
        }
    }
    let avatar = optional("avatar_url", input.avatar_url.as_ref(), 500)?;
    if avatar
        .as_ref()
        .is_some_and(|url| !url.starts_with("https://"))
    {
        return Err(AppError::invalid("La foto debe ser un enlace https."));
    }
    sqlx::query(sql)
        .bind(input.staff_id)
        .bind(text("name", &input.name, 120)?)
        .bind(slug(&input.slug, 120)?)
        .bind(optional("role_title", input.role_title.as_ref(), 120)?)
        .bind(optional("bio", input.bio.as_ref(), 2000)?)
        .bind(avatar)
        .bind(id)
        .bind(tenant.tenant_id)
        .execute(&state.db)
        .await
        .map_err(taken)?;
    author(state, tenant, id).await
}

fn taken(error: sqlx::Error) -> AppError {
    AppError::duplicate(error, "slug_taken", "Ese slug ya está en uso.")
}

/// Crea un autor
#[utoipa::path(post, path = "/web/authors", tag = "web", security(("keycloak" = [])),
    params(("X-Tenant-Id" = Option<Uuid>, Header)), request_body = AuthorInput,
    responses((status = 201, body = Data<Author>), (status = 400, body = Problem), (status = 409, body = Problem)))]
async fn create_author(
    State(state): State<AppState>,
    tenant: TenantContext,
    Body(input): Body<AuthorInput>,
) -> ApiResult<(StatusCode, Json<Data<Author>>)> {
    tenant.require(Permission::WebWrite)?;
    let sql =
        "INSERT INTO web_authors (staff_id, name, slug, role_title, bio, avatar_url, id, tenant_id)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?)";
    let data = save_author(&state, &tenant, sql, Id::new(), &input).await?;
    Ok((StatusCode::CREATED, Json(Data { data })))
}

/// Reemplaza los datos de un autor
#[utoipa::path(put, path = "/web/authors/{id}", tag = "web", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)), request_body = AuthorInput,
    responses((status = 200, body = Data<Author>), (status = 404, body = Problem), (status = 409, body = Problem)))]
async fn update_author(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
    Body(input): Body<AuthorInput>,
) -> ApiResult<Json<Data<Author>>> {
    tenant.require(Permission::WebWrite)?;
    let sql = "UPDATE web_authors SET staff_id = ?, name = ?, slug = ?, role_title = ?, bio = ?, avatar_url = ?
               WHERE id = ? AND tenant_id = ?";
    let data = save_author(&state, &tenant, sql, id, &input).await?;
    state.web.changed(tenant.tenant_id, "autor");
    Ok(Json(Data { data }))
}

/// Elimina un autor sin artículos
#[utoipa::path(delete, path = "/web/authors/{id}", tag = "web", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 204), (status = 404, body = Problem), (status = 409, body = Problem)))]
async fn remove_author(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::WebWrite)?;
    author(&state, &tenant, id).await?;
    sqlx::query("DELETE FROM web_authors WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(|error| match error.as_database_error() {
            Some(e) if e.is_foreign_key_violation() => AppError::Conflict(
                "author_in_use",
                "El autor tiene artículos. Reasígnalos antes de eliminarlo.".into(),
            ),
            _ => error.into(),
        })?;
    Ok(StatusCode::NO_CONTENT)
}

/// Categorías o etiquetas del blog
#[utoipa::path(get, path = "/web/taxonomies/{kind}", tag = "web", security(("keycloak" = [])),
    params(("kind" = Taxonomy, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Data<Vec<TermRow>>)))]
async fn terms(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(kind): Path<Taxonomy>,
) -> ApiResult<Json<Data<Vec<TermRow>>>> {
    tenant.require(Permission::WebRead)?;
    let usage = match kind {
        Taxonomy::Categories => "web_posts u WHERE u.category_id = x.id",
        Taxonomy::Tags => "web_post_tags u WHERE u.tag_id = x.id",
    };
    let data = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT x.id, x.slug, x.name, (SELECT COUNT(*) FROM {usage}) AS posts
         FROM web_{} x WHERE x.tenant_id = ? ORDER BY x.name, x.id",
        kind.as_str()
    )))
    .bind(tenant.tenant_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(Data { data }))
}

/// Crea una categoría o etiqueta
#[utoipa::path(post, path = "/web/taxonomies/{kind}", tag = "web", security(("keycloak" = [])),
    params(("kind" = Taxonomy, Path), ("X-Tenant-Id" = Option<Uuid>, Header)), request_body = TermInput,
    responses((status = 201, body = Data<Term>), (status = 400, body = Problem), (status = 409, body = Problem)))]
async fn create_term(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(kind): Path<Taxonomy>,
    Body(input): Body<TermInput>,
) -> ApiResult<(StatusCode, Json<Data<Term>>)> {
    tenant.require(Permission::WebWrite)?;
    let data = Term {
        id: Id::new(),
        slug: slug(&input.slug, 120)?,
        name: text("name", &input.name, 120)?,
    };
    sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO web_{} (id, tenant_id, slug, name) VALUES (?, ?, ?, ?)",
        kind.as_str()
    )))
    .bind(data.id)
    .bind(tenant.tenant_id)
    .bind(&data.slug)
    .bind(&data.name)
    .execute(&state.db)
    .await
    .map_err(taken)?;
    Ok((StatusCode::CREATED, Json(Data { data })))
}

/// Cambia una categoría o etiqueta
#[utoipa::path(put, path = "/web/taxonomies/{kind}/{id}", tag = "web", security(("keycloak" = [])),
    params(("kind" = Taxonomy, Path), ("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    request_body = TermInput,
    responses((status = 200, body = Data<Term>), (status = 404, body = Problem), (status = 409, body = Problem)))]
async fn update_term(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path((kind, id)): Path<(Taxonomy, Id)>,
    Body(input): Body<TermInput>,
) -> ApiResult<Json<Data<Term>>> {
    tenant.require(Permission::WebWrite)?;
    let data = Term {
        id,
        slug: slug(&input.slug, 120)?,
        name: text("name", &input.name, 120)?,
    };
    let result = sqlx::query(AssertSqlSafe(format!(
        "UPDATE web_{} SET slug = ?, name = ? WHERE id = ? AND tenant_id = ?",
        kind.as_str()
    )))
    .bind(&data.slug)
    .bind(&data.name)
    .bind(id)
    .bind(tenant.tenant_id)
    .execute(&state.db)
    .await
    .map_err(taken)?;
    found(result.rows_affected())?;
    state.web.changed(tenant.tenant_id, kind.as_str());
    Ok(Json(Data { data }))
}

/// Elimina una categoría o etiqueta; sus artículos quedan sin ella
#[utoipa::path(delete, path = "/web/taxonomies/{kind}/{id}", tag = "web", security(("keycloak" = [])),
    params(("kind" = Taxonomy, Path), ("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 204), (status = 404, body = Problem)))]
async fn remove_term(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path((kind, id)): Path<(Taxonomy, Id)>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::WebWrite)?;
    let result = sqlx::query(AssertSqlSafe(format!(
        "DELETE FROM web_{} WHERE id = ? AND tenant_id = ?",
        kind.as_str()
    )))
    .bind(id)
    .bind(tenant.tenant_id)
    .execute(&state.db)
    .await?;
    found(result.rows_affected())?;
    state.web.changed(tenant.tenant_id, kind.as_str());
    Ok(StatusCode::NO_CONTENT)
}

fn found(rows: u64) -> ApiResult<()> {
    match rows {
        0 => Err(AppError::NotFound(
            "La categoría o etiqueta no existe.".into(),
        )),
        _ => Ok(()),
    }
}
