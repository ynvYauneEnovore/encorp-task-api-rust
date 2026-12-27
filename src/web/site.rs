//! Lo que consulta el sitio público, sin sesión.

use std::collections::BTreeMap;

use axum::{
    Json,
    extract::State,
    http::{HeaderName, HeaderValue, header},
    response::IntoResponse,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, MySql, QueryBuilder, types::Json as JsonText};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};

use super::{WebLocale, limits::ClientIp};
use crate::{
    error::{ApiResult, AppError, Problem},
    http::{Data, Page, Paging, Path, Query},
    id::Id,
    images,
    state::AppState,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(posts))
        .routes(routes!(post))
        .routes(routes!(export))
        .routes(routes!(testimonials))
        .routes(routes!(cover))
        .routes(routes!(photo))
}

type Cached = [(HeaderName, HeaderValue); 1];

fn cache(value: &'static str) -> Cached {
    [(header::CACHE_CONTROL, HeaderValue::from_static(value))]
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SiteLocale {
    /// Por defecto, español.
    locale: Option<WebLocale>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SiteFilter {
    /// Slug de la categoría.
    category: Option<String>,
    /// Slug de la etiqueta.
    tag: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SiteTerm {
    slug: String,
    name: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SiteAuthor {
    name: String,
    slug: String,
    role_title: Option<String>,
    avatar_url: Option<String>,
}

/// Datos de un artículo que no dependen del idioma. Las imágenes propias son relativas a `/v1`.
#[derive(Serialize, ToSchema, FromRow)]
pub struct SitePost {
    pub id: Id,
    pub featured: bool,
    pub comments_open: bool,
    pub published_at: DateTime<Utc>,
    pub cover_url: Option<String>,
    #[schema(value_type = SiteAuthor)]
    pub author: JsonText<SiteAuthor>,
    #[schema(value_type = Option<SiteTerm>)]
    pub category: Option<JsonText<SiteTerm>>,
    #[schema(value_type = Vec<SiteTerm>)]
    pub tags: JsonText<Vec<SiteTerm>>,
    /// Slug del artículo en cada idioma disponible.
    #[schema(value_type = Object, example = json!({ "es": "hola", "en": "hello" }))]
    pub alternates: JsonText<BTreeMap<String, String>>,
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct SiteText {
    #[sqlx(try_from = "String")]
    pub locale: WebLocale,
    pub slug: String,
    pub title: String,
    pub excerpt: Option<String>,
    pub seo_title: Option<String>,
    pub seo_description: Option<String>,
    pub reading_minutes: Option<i32>,
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct SiteEntry {
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub post: SitePost,
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub text: SiteText,
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct SiteArticle {
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub entry: SiteEntry,
    pub content_md: Option<String>,
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct SiteTestimonial {
    pub id: Id,
    pub author_name: String,
    pub author_role: Option<String>,
    pub company: Option<String>,
    pub location: Option<String>,
    pub avatar_url: Option<String>,
    pub project_slug: Option<String>,
    pub rating: Option<i8>,
    /// Español si no está en el idioma pedido.
    #[sqlx(try_from = "String")]
    pub locale: WebLocale,
    pub quote: String,
}

const COLUMNS: &str = "SELECT p.id, p.featured, p.comments_open, p.published_at, p.cover_url,
        JSON_OBJECT('name', a.name, 'slug', a.slug, 'role_title', a.role_title,
                    'avatar_url', COALESCE(a.avatar_url, s.avatar_url)) AS author,
        IF(c.id IS NULL, NULL, JSON_OBJECT('slug', c.slug, 'name', c.name)) AS category,
        COALESCE((SELECT JSON_ARRAYAGG(JSON_OBJECT('slug', g.slug, 'name', g.name) ORDER BY g.name)
                  FROM web_post_tags pt JOIN web_tags g ON g.id = pt.tag_id WHERE pt.post_id = p.id), '[]') AS tags,
        (SELECT JSON_OBJECTAGG(l.locale, l.slug) FROM web_post_translations l WHERE l.post_id = p.id) AS alternates,
        tr.locale, tr.slug, tr.title, tr.excerpt, tr.seo_title, tr.seo_description, tr.reading_minutes";

const FROM: &str = " FROM web_posts p
     JOIN web_post_translations tr ON tr.post_id = p.id
     JOIN web_authors a ON a.id = p.author_id
     LEFT JOIN staff s ON s.id = a.staff_id
     LEFT JOIN web_categories c ON c.id = p.category_id";

/// Visible: publicado o programado cuya fecha ya llegó.
const VISIBLE: &str = " WHERE p.status IN ('scheduled', 'published') AND p.published_at <= UTC_TIMESTAMP() AND p.tenant_id = ";

/// Artículos publicados que existen en un idioma, primero los destacados
#[utoipa::path(get, path = "/site/posts", tag = "sitio", params(Paging, SiteLocale, SiteFilter),
    responses((status = 200, body = Page<SiteEntry>), (status = 429, body = Problem)))]
async fn posts(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Query(paging): Query<Paging>,
    Query(SiteLocale { locale }): Query<SiteLocale>,
    Query(filter): Query<SiteFilter>,
) -> ApiResult<(Cached, Json<Page<SiteEntry>>)> {
    let tenant = state.web.site()?;
    state.web.reads.check(&ip)?;
    let conditions = |query: &mut QueryBuilder<MySql>| {
        query
            .push(FROM)
            .push(VISIBLE)
            .push_bind(tenant)
            .push(" AND tr.locale = ")
            .push_bind(locale.unwrap_or(WebLocale::Es).as_str());
        if let Some(category) = &filter.category {
            query.push(" AND c.slug = ").push_bind(category.clone());
        }
        if let Some(tag) = &filter.tag {
            query
                .push(" AND EXISTS (SELECT 1 FROM web_post_tags x JOIN web_tags y ON y.id = x.tag_id WHERE x.post_id = p.id AND y.slug = ")
                .push_bind(tag.clone())
                .push(")");
        }
    };
    let mut count = QueryBuilder::new("SELECT COUNT(*)");
    conditions(&mut count);
    let total = count.build_query_scalar().fetch_one(&state.db).await?;
    let mut query = QueryBuilder::new(COLUMNS);
    conditions(&mut query);
    query
        .push(" ORDER BY p.featured DESC, p.published_at DESC, p.id DESC LIMIT ")
        .push_bind(paging.limit())
        .push(" OFFSET ")
        .push_bind(paging.offset());
    let data = query.build_query_as().fetch_all(&state.db).await?;
    let meta = paging.meta(total);
    Ok((cache("public, max-age=60"), Json(Page { data, meta })))
}

/// Un artículo publicado, por su slug en un idioma
#[utoipa::path(get, path = "/site/posts/{slug}", tag = "sitio", params(("slug" = String, Path), SiteLocale),
    responses((status = 200, body = Data<SiteArticle>), (status = 404, body = Problem), (status = 429, body = Problem)))]
async fn post(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Path(slug): Path<String>,
    Query(SiteLocale { locale }): Query<SiteLocale>,
) -> ApiResult<(Cached, Json<Data<SiteArticle>>)> {
    let tenant = state.web.site()?;
    state.web.reads.check(&ip)?;
    let mut query = QueryBuilder::<MySql>::new(COLUMNS);
    let data = query
        .push(", tr.content_md")
        .push(FROM)
        .push(VISIBLE)
        .push_bind(tenant)
        .push(" AND tr.locale = ")
        .push_bind(locale.unwrap_or(WebLocale::Es).as_str())
        .push(" AND tr.slug = ")
        .push_bind(slug)
        .build_query_as()
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("El artículo no existe.".into()))?;
    Ok((cache("public, max-age=60"), Json(Data { data })))
}

/// Todos los artículos publicados en todos los idiomas, para generar el sitio
#[utoipa::path(get, path = "/site/export", tag = "sitio",
    responses((status = 200, body = Data<Vec<SiteArticle>>), (status = 429, body = Problem)))]
async fn export(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
) -> ApiResult<(Cached, Json<Data<Vec<SiteArticle>>>)> {
    let tenant = state.web.site()?;
    state.web.reads.check(&ip)?;
    let data = QueryBuilder::<MySql>::new(COLUMNS)
        .push(", tr.content_md")
        .push(FROM)
        .push(VISIBLE)
        .push_bind(tenant)
        .push(" ORDER BY p.published_at DESC, p.id DESC, tr.locale")
        .build_query_as()
        .fetch_all(&state.db)
        .await?;
    Ok((cache("public, max-age=60"), Json(Data { data })))
}

/// Testimonios publicados
#[utoipa::path(get, path = "/site/testimonials", tag = "sitio", params(SiteLocale),
    responses((status = 200, body = Data<Vec<SiteTestimonial>>), (status = 429, body = Problem)))]
async fn testimonials(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Query(SiteLocale { locale }): Query<SiteLocale>,
) -> ApiResult<(Cached, Json<Data<Vec<SiteTestimonial>>>)> {
    let tenant = state.web.site()?;
    state.web.reads.check(&ip)?;
    let data = sqlx::query_as(
        "SELECT t.id, t.author_name, x.author_role, t.company, t.location, t.avatar_url, t.project_slug, t.rating,
                x.locale, x.quote
         FROM web_testimonials t
         JOIN web_testimonial_translations x ON x.testimonial_id = t.id
          AND x.locale = COALESCE((SELECT y.locale FROM web_testimonial_translations y
                                   WHERE y.testimonial_id = t.id AND y.locale = ?), 'es')
         WHERE t.tenant_id = ? AND t.status = 'published'
         ORDER BY t.sort_order, t.created_at DESC, t.id",
    )
    .bind(locale.unwrap_or(WebLocale::Es).as_str())
    .bind(tenant)
    .fetch_all(&state.db)
    .await?;
    Ok((cache("public, max-age=300"), Json(Data { data })))
}

/// Portada de un artículo
#[utoipa::path(get, path = "/site/covers/{id}", tag = "sitio", params(("id" = Uuid, Path)),
    responses((status = 200, content_type = "image/*"), (status = 404, body = Problem)))]
async fn cover(State(state): State<AppState>, Path(id): Path<Id>) -> ApiResult<impl IntoResponse> {
    let image = sqlx::query_as("SELECT mime_type, data FROM web_post_covers WHERE post_id = ?")
        .bind(id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("El artículo no tiene portada.".into()))?;
    Ok(images::respond(image))
}

/// Foto de un testimonio
#[utoipa::path(get, path = "/site/testimonials/{id}/photo", tag = "sitio", params(("id" = Uuid, Path)),
    responses((status = 200, content_type = "image/*"), (status = 404, body = Problem)))]
async fn photo(State(state): State<AppState>, Path(id): Path<Id>) -> ApiResult<impl IntoResponse> {
    let image = sqlx::query_as(
        "SELECT mime_type, data FROM web_testimonial_avatars WHERE testimonial_id = ?",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("El testimonio no tiene foto.".into()))?;
    Ok(images::respond(image))
}
