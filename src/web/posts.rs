//! Artículos del blog, tal como los administra el equipo.

use axum::{
    Json,
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, FromRow, MySql, MySqlConnection, QueryBuilder, types::Json as JsonText};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{
    router::{OpenApiRouter, UtoipaMethodRouterExt},
    routes,
};

use super::{WebLocale, check_locales, optional, slug};
use crate::{
    access::{Permission, TenantContext},
    error::{ApiResult, AppError, Problem},
    http::{Body, Data, FORM_OVERHEAD, Form, Page, Paging, Path, Query, Upload, text},
    id::Id,
    images,
    state::AppState,
    text_enum,
};

const MAX_COVER: usize = 3 * 1024 * 1024;
const MAX_CONTENT: usize = 500_000;
/// El texto en cinco idiomas supera el límite de 2 MB que trae Axum.
const MAX_BODY: usize = 8 * 1024 * 1024;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, create).layer(DefaultBodyLimit::max(MAX_BODY)))
        .routes(routes!(get, update, remove).layer(DefaultBodyLimit::max(MAX_BODY)))
        .routes(
            routes!(set_cover, remove_cover)
                .layer(DefaultBodyLimit::max(MAX_COVER + FORM_OVERHEAD)),
        )
}

text_enum! {
    pub enum PostStatus {
        Draft => "draft",
        Scheduled => "scheduled",
        Published => "published",
        Archived => "archived",
    }
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct Translation {
    #[sqlx(try_from = "String")]
    pub locale: WebLocale,
    pub slug: String,
    pub title: String,
    pub excerpt: Option<String>,
    pub content_md: Option<String>,
    pub seo_title: Option<String>,
    pub seo_description: Option<String>,
    pub reading_minutes: Option<i32>,
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct Post {
    pub id: Id,
    pub author_id: Id,
    pub category_id: Option<Id>,
    /// Relativa a `/v1`.
    pub cover_url: Option<String>,
    #[sqlx(try_from = "String")]
    pub status: PostStatus,
    pub featured: bool,
    pub comments_open: bool,
    pub published_at: Option<DateTime<Utc>>,
    #[schema(value_type = Vec<Id>)]
    pub tag_ids: JsonText<Vec<Id>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[sqlx(skip)]
    pub translations: Vec<Translation>,
}

/// Artículo en una lista, con el título en español.
#[derive(Serialize, ToSchema, FromRow)]
pub struct PostSummary {
    pub id: Id,
    pub title: String,
    pub slug: String,
    #[sqlx(try_from = "String")]
    pub status: PostStatus,
    pub featured: bool,
    pub comments_open: bool,
    pub published_at: Option<DateTime<Utc>>,
    pub cover_url: Option<String>,
    pub author_name: String,
    pub category_name: Option<String>,
    #[schema(value_type = Vec<WebLocale>)]
    pub locales: JsonText<Vec<WebLocale>>,
    pub pending_comments: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Deserialize, ToSchema)]
pub struct TranslationInput {
    locale: WebLocale,
    slug: String,
    title: String,
    excerpt: Option<String>,
    content_md: Option<String>,
    seo_title: Option<String>,
    seo_description: Option<String>,
}

fn open() -> bool {
    true
}

#[derive(Deserialize, ToSchema)]
pub struct PostInput {
    author_id: Id,
    category_id: Option<Id>,
    status: PostStatus,
    #[serde(default)]
    featured: bool,
    #[serde(default = "open")]
    comments_open: bool,
    /// Obligatoria para programar; al publicar sin fecha se usa la actual.
    published_at: Option<DateTime<Utc>>,
    #[serde(default)]
    tag_ids: Vec<Id>,
    /// El español es obligatorio.
    translations: Vec<TranslationInput>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PostFilter {
    status: Option<PostStatus>,
    /// Busca en el título y el slug de cualquier idioma.
    q: Option<String>,
}

/// Minutos de lectura a 200 palabras por minuto, sin contar los bloques de código.
fn reading_minutes(markdown: &str) -> i32 {
    let words: usize = markdown
        .split("```")
        .step_by(2)
        .map(|prose| prose.split_whitespace().count())
        .sum();
    i32::try_from((words + 100) / 200)
        .unwrap_or(i32::MAX)
        .max(1)
}

async fn find(state: &AppState, tenant: &TenantContext, id: Id) -> ApiResult<Post> {
    let mut post: Post = sqlx::query_as(
        "SELECT p.id, p.author_id, p.category_id, p.cover_url, p.status, p.featured, p.comments_open,
                p.published_at, p.created_at, p.updated_at,
                COALESCE((SELECT JSON_ARRAYAGG(t.tag_id) FROM web_post_tags t WHERE t.post_id = p.id), '[]') AS tag_ids
         FROM web_posts p WHERE p.id = ? AND p.tenant_id = ?",
    )
    .bind(id)
    .bind(tenant.tenant_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("El artículo no existe.".into()))?;
    post.translations = sqlx::query_as(
        "SELECT locale, slug, title, excerpt, content_md, seo_title, seo_description, reading_minutes
         FROM web_post_translations WHERE post_id = ? ORDER BY locale",
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    Ok(post)
}

/// Artículos del blog, también los que no se publicaron
#[utoipa::path(get, path = "/web/posts", tag = "web", security(("keycloak" = [])),
    params(Paging, PostFilter, ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Page<PostSummary>)))]
async fn list(
    State(state): State<AppState>,
    tenant: TenantContext,
    Query(paging): Query<Paging>,
    Query(filter): Query<PostFilter>,
) -> ApiResult<Json<Page<PostSummary>>> {
    tenant.require(Permission::WebRead)?;
    let search = filter.q.as_deref().map(str::trim).filter(|q| !q.is_empty());
    let conditions = |query: &mut QueryBuilder<MySql>| {
        query
            .push(" WHERE p.tenant_id = ")
            .push_bind(tenant.tenant_id);
        if let Some(status) = filter.status {
            query.push(" AND p.status = ").push_bind(status.as_str());
        }
        if let Some(search) = search {
            query
                .push(" AND EXISTS (SELECT 1 FROM web_post_translations x WHERE x.post_id = p.id AND LOCATE(")
                .push_bind(search.to_owned())
                .push(", CONCAT_WS(' ', x.title, x.slug)) > 0)");
        }
    };
    let mut count = QueryBuilder::new("SELECT COUNT(*) FROM web_posts p");
    conditions(&mut count);
    let total = count.build_query_scalar().fetch_one(&state.db).await?;
    let mut query = QueryBuilder::new(
        "SELECT p.id, tr.title, tr.slug, p.status, p.featured, p.comments_open, p.published_at, p.cover_url,
                a.name AS author_name, c.name AS category_name, p.created_at, p.updated_at,
                (SELECT JSON_ARRAYAGG(l.locale ORDER BY l.locale) FROM web_post_translations l WHERE l.post_id = p.id) AS locales,
                (SELECT COUNT(*) FROM web_comments w WHERE w.post_id = p.id AND w.status = 'pending') AS pending_comments
         FROM web_posts p
         JOIN web_post_translations tr ON tr.post_id = p.id AND tr.locale = 'es'
         JOIN web_authors a ON a.id = p.author_id
         LEFT JOIN web_categories c ON c.id = p.category_id",
    );
    conditions(&mut query);
    query
        .push(" ORDER BY COALESCE(p.published_at, p.updated_at) DESC, p.id DESC LIMIT ")
        .push_bind(paging.limit())
        .push(" OFFSET ")
        .push_bind(paging.offset());
    let data = query.build_query_as().fetch_all(&state.db).await?;
    Ok(Json(Page {
        data,
        meta: paging.meta(total),
    }))
}

/// Un artículo con todos sus idiomas
#[utoipa::path(get, path = "/web/posts/{id}", tag = "web", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Data<Post>), (status = 404, body = Problem)))]
async fn get(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
) -> ApiResult<Json<Data<Post>>> {
    tenant.require(Permission::WebRead)?;
    let data = find(&state, &tenant, id).await?;
    Ok(Json(Data { data }))
}

/// El autor, la categoría y las etiquetas existen en la organización.
async fn check_references(
    db: &mut MySqlConnection,
    tenant: Id,
    input: &PostInput,
) -> ApiResult<()> {
    let references = [
        ("web_authors", vec![input.author_id], "El autor no existe."),
        (
            "web_categories",
            Vec::from_iter(input.category_id),
            "La categoría no existe.",
        ),
        (
            "web_tags",
            input.tag_ids.clone(),
            "Alguna etiqueta no existe.",
        ),
    ];
    for (table, ids, detail) in references {
        for id in ids {
            let exists: bool = sqlx::query_scalar(AssertSqlSafe(format!(
                "SELECT EXISTS (SELECT 1 FROM {table} WHERE id = ? AND tenant_id = ?)"
            )))
            .bind(id)
            .bind(tenant)
            .fetch_one(&mut *db)
            .await?;
            if !exists {
                return Err(AppError::invalid(detail));
            }
        }
    }
    Ok(())
}

/// Reemplaza idiomas y etiquetas por los recibidos.
async fn write_parts(db: &mut MySqlConnection, id: Id, input: &PostInput) -> ApiResult<()> {
    sqlx::query("DELETE FROM web_post_translations WHERE post_id = ?")
        .bind(id)
        .execute(&mut *db)
        .await?;
    for t in &input.translations {
        let content = t.content_md.as_deref().unwrap_or_default();
        if content.chars().count() > MAX_CONTENT {
            return Err(AppError::invalid("El contenido es demasiado largo."));
        }
        sqlx::query(
            "INSERT INTO web_post_translations
               (post_id, locale, slug, title, excerpt, content_md, seo_title, seo_description, reading_minutes)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(t.locale.as_str())
        .bind(slug(&t.slug, 160)?)
        .bind(text("title", &t.title, 200)?)
        .bind(optional("excerpt", t.excerpt.as_ref(), 1000)?)
        .bind(content)
        .bind(optional("seo_title", t.seo_title.as_ref(), 200)?)
        .bind(optional("seo_description", t.seo_description.as_ref(), 320)?)
        .bind(reading_minutes(content))
        .execute(&mut *db)
        .await
        .map_err(|error| {
            let detail = "Ya existe un artículo con ese slug en ese idioma.";
            AppError::duplicate(error, "slug_taken", detail)
        })?;
    }
    sqlx::query("DELETE FROM web_post_tags WHERE post_id = ?")
        .bind(id)
        .execute(&mut *db)
        .await?;
    for tag in &input.tag_ids {
        sqlx::query("INSERT IGNORE INTO web_post_tags (post_id, tag_id) VALUES (?, ?)")
            .bind(id)
            .bind(tag)
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}

/// Guarda un artículo: las dos consultas reciben los mismos valores en el mismo orden.
async fn save(
    state: &AppState,
    tenant: &TenantContext,
    sql: &'static str,
    id: Id,
    before: Option<&Post>,
    input: &PostInput,
) -> ApiResult<Post> {
    let locales: Vec<WebLocale> = input.translations.iter().map(|t| t.locale).collect();
    check_locales(&locales)?;
    if input.tag_ids.len() > 30 {
        return Err(AppError::invalid("Hasta 30 etiquetas por artículo."));
    }
    let published_at = match input.status {
        PostStatus::Scheduled if input.published_at.is_none() => {
            return Err(AppError::invalid(
                "Indica la fecha para programar la publicación.",
            ));
        }
        PostStatus::Published => input
            .published_at
            .or_else(|| before.and_then(|post| post.published_at))
            .or_else(|| Some(Utc::now())),
        _ => input.published_at,
    };
    let mut tx = state.db.begin().await?;
    check_references(&mut tx, tenant.tenant_id, input).await?;
    sqlx::query(sql)
        .bind(input.author_id)
        .bind(input.category_id)
        .bind(input.status.as_str())
        .bind(input.featured)
        .bind(input.comments_open)
        // Como DATETIME: un TIMESTAMP no pasa del año 2038.
        .bind(published_at.map(|date| date.naive_utc()))
        .bind(id)
        .bind(tenant.tenant_id)
        .execute(&mut *tx)
        .await?;
    write_parts(&mut tx, id, input).await?;
    tx.commit().await?;
    let post = find(state, tenant, id).await?;
    if before.is_some_and(visible) || visible(&post) {
        state.web.changed(tenant.tenant_id, "artículo");
    }
    Ok(post)
}

fn visible(post: &Post) -> bool {
    post.status == PostStatus::Published
}

/// Crea un artículo
#[utoipa::path(post, path = "/web/posts", tag = "web", security(("keycloak" = [])),
    params(("X-Tenant-Id" = Option<Uuid>, Header)), request_body = PostInput,
    responses((status = 201, body = Data<Post>), (status = 400, body = Problem), (status = 409, body = Problem)))]
async fn create(
    State(state): State<AppState>,
    tenant: TenantContext,
    Body(input): Body<PostInput>,
) -> ApiResult<(StatusCode, Json<Data<Post>>)> {
    tenant.require(Permission::WebWrite)?;
    let sql = "INSERT INTO web_posts
                 (author_id, category_id, status, featured, comments_open, published_at, id, tenant_id)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?)";
    let data = save(&state, &tenant, sql, Id::new(), None, &input).await?;
    Ok((StatusCode::CREATED, Json(Data { data })))
}

/// Reemplaza un artículo con todos sus idiomas y etiquetas; la portada se conserva
#[utoipa::path(put, path = "/web/posts/{id}", tag = "web", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)), request_body = PostInput,
    responses((status = 200, body = Data<Post>), (status = 404, body = Problem), (status = 409, body = Problem)))]
async fn update(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
    Body(input): Body<PostInput>,
) -> ApiResult<Json<Data<Post>>> {
    tenant.require(Permission::WebWrite)?;
    let before = find(&state, &tenant, id).await?;
    let sql = "UPDATE web_posts SET author_id = ?, category_id = ?, status = ?, featured = ?,
                 comments_open = ?, published_at = ?
               WHERE id = ? AND tenant_id = ?";
    let data = save(&state, &tenant, sql, id, Some(&before), &input).await?;
    Ok(Json(Data { data }))
}

/// Elimina un artículo con sus comentarios
#[utoipa::path(delete, path = "/web/posts/{id}", tag = "web", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 204), (status = 404, body = Problem)))]
async fn remove(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::WebWrite)?;
    let before = find(&state, &tenant, id).await?;
    sqlx::query("DELETE FROM web_posts WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await?;
    if visible(&before) {
        state.web.changed(tenant.tenant_id, "artículo");
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Sube o reemplaza la portada: PNG, JPG o WebP de hasta 3 MB
#[utoipa::path(put, path = "/web/posts/{id}/cover", tag = "web", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    request_body(content = Upload, content_type = "multipart/form-data"),
    responses((status = 200, body = Data<Post>), (status = 400, body = Problem), (status = 404, body = Problem),
              (status = 413, body = Problem)))]
async fn set_cover(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
    form: Form,
) -> ApiResult<Json<Data<Post>>> {
    tenant.require(Permission::WebWrite)?;
    find(&state, &tenant, id).await?;
    let (mime, data) = images::receive(form, MAX_COVER).await?;
    let mut tx = state.db.begin().await?;
    sqlx::query("REPLACE INTO web_post_covers (post_id, mime_type, data) VALUES (?, ?, ?)")
        .bind(id)
        .bind(mime)
        .bind(data)
        .execute(&mut *tx)
        .await?;
    let url = format!("/site/covers/{id}?v={}", Utc::now().timestamp_millis());
    sqlx::query("UPDATE web_posts SET cover_url = ? WHERE id = ?")
        .bind(url)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let data = find(&state, &tenant, id).await?;
    if visible(&data) {
        state.web.changed(tenant.tenant_id, "portada");
    }
    Ok(Json(Data { data }))
}

/// Quita la portada
#[utoipa::path(delete, path = "/web/posts/{id}/cover", tag = "web", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 204), (status = 404, body = Problem)))]
async fn remove_cover(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::WebWrite)?;
    let post = find(&state, &tenant, id).await?;
    let mut tx = state.db.begin().await?;
    sqlx::query("DELETE FROM web_post_covers WHERE post_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE web_posts SET cover_url = NULL WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    if visible(&post) {
        state.web.changed(tenant.tenant_id, "portada");
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::reading_minutes;

    #[test]
    fn code_does_not_count_as_reading() {
        assert_eq!(reading_minutes(""), 1);
        assert_eq!(reading_minutes(&"palabra ".repeat(500)), 3);
        let code = format!("hola\n```\n{}\n```\nfin", "x ".repeat(5000));
        assert_eq!(reading_minutes(&code), 1);
    }
}
