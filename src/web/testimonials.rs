//! Testimonios de clientes.

use axum::{
    Json,
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, FromRow, types::Json as JsonText};
use utoipa::ToSchema;
use utoipa_axum::{
    router::{OpenApiRouter, UtoipaMethodRouterExt},
    routes,
};

use super::{WebLocale, check_locales, optional, slug};
use crate::{
    access::{Permission, TenantContext},
    error::{ApiResult, AppError, Problem},
    http::{Body, Data, FORM_OVERHEAD, Form, Path, Upload, text},
    id::Id,
    images,
    state::AppState,
    text_enum,
};

const MAX_PHOTO: usize = 2 * 1024 * 1024;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(reorder))
        .routes(routes!(update, remove))
        .routes(
            routes!(set_photo, remove_photo)
                .layer(DefaultBodyLimit::max(MAX_PHOTO + FORM_OVERHEAD)),
        )
}

text_enum! {
    pub enum TestimonialStatus {
        Draft => "draft",
        Published => "published",
    }
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Quote {
    locale: WebLocale,
    quote: String,
    author_role: Option<String>,
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct Testimonial {
    pub id: Id,
    pub author_name: String,
    pub company: Option<String>,
    pub location: Option<String>,
    /// Relativa a `/v1`.
    pub avatar_url: Option<String>,
    pub project_slug: Option<String>,
    pub rating: Option<i8>,
    #[sqlx(try_from = "String")]
    pub status: TestimonialStatus,
    #[schema(value_type = Vec<Quote>)]
    pub translations: JsonText<Vec<Quote>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Deserialize, ToSchema)]
pub struct TestimonialInput {
    author_name: String,
    company: Option<String>,
    location: Option<String>,
    project_slug: Option<String>,
    #[schema(minimum = 1, maximum = 5)]
    rating: Option<i8>,
    status: TestimonialStatus,
    /// El español es obligatorio.
    translations: Vec<Quote>,
}

#[derive(Deserialize, ToSchema)]
pub struct Order {
    /// Todos los testimonios, en el orden en que deben mostrarse.
    ids: Vec<Id>,
}

const SELECT: &str = "SELECT t.id, t.author_name, t.company, t.location, t.avatar_url, t.project_slug, t.rating, t.status,
        t.created_at, t.updated_at,
        COALESCE((SELECT JSON_ARRAYAGG(JSON_OBJECT('locale', x.locale, 'quote', x.quote, 'author_role', x.author_role)
                                       ORDER BY x.locale)
                  FROM web_testimonial_translations x WHERE x.testimonial_id = t.id), '[]') AS translations
     FROM web_testimonials t";

async fn find(state: &AppState, tenant: &TenantContext, id: Id) -> ApiResult<Testimonial> {
    sqlx::query_as(AssertSqlSafe(format!(
        "{SELECT} WHERE t.id = ? AND t.tenant_id = ?"
    )))
    .bind(id)
    .bind(tenant.tenant_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("El testimonio no existe.".into()))
}

/// Testimonios en el orden en que se muestran
#[utoipa::path(get, path = "/web/testimonials", tag = "web", security(("keycloak" = [])),
    params(("X-Tenant-Id" = Option<Uuid>, Header)), responses((status = 200, body = Data<Vec<Testimonial>>)))]
async fn list(
    State(state): State<AppState>,
    tenant: TenantContext,
) -> ApiResult<Json<Data<Vec<Testimonial>>>> {
    tenant.require(Permission::WebRead)?;
    let data = sqlx::query_as(AssertSqlSafe(format!(
        "{SELECT} WHERE t.tenant_id = ? ORDER BY t.sort_order, t.created_at DESC, t.id"
    )))
    .bind(tenant.tenant_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(Data { data }))
}

/// Guarda un testimonio: las dos consultas reciben los mismos valores en el mismo orden.
async fn save(
    state: &AppState,
    tenant: &TenantContext,
    sql: &'static str,
    id: Id,
    before: Option<TestimonialStatus>,
    input: &TestimonialInput,
) -> ApiResult<Testimonial> {
    let locales: Vec<WebLocale> = input.translations.iter().map(|t| t.locale).collect();
    check_locales(&locales)?;
    if input.rating.is_some_and(|stars| !(1..=5).contains(&stars)) {
        return Err(AppError::invalid("La puntuación va de 1 a 5."));
    }
    let project = optional("project_slug", input.project_slug.as_ref(), 160)?
        .map(|value| slug(&value, 160))
        .transpose()?;
    let mut tx = state.db.begin().await?;
    sqlx::query(sql)
        .bind(text("author_name", &input.author_name, 120)?)
        .bind(optional("company", input.company.as_ref(), 160)?)
        .bind(optional("location", input.location.as_ref(), 120)?)
        .bind(project)
        .bind(input.rating)
        .bind(input.status.as_str())
        .bind(id)
        .bind(tenant.tenant_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM web_testimonial_translations WHERE testimonial_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    for t in &input.translations {
        sqlx::query(
            "INSERT INTO web_testimonial_translations (testimonial_id, locale, quote, author_role)
             VALUES (?, ?, ?, ?)",
        )
        .bind(id)
        .bind(t.locale.as_str())
        .bind(text("quote", &t.quote, 600)?)
        .bind(optional("author_role", t.author_role.as_ref(), 120)?)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    if [before, Some(input.status)].contains(&Some(TestimonialStatus::Published)) {
        state.web.changed(tenant.tenant_id, "testimonio");
    }
    find(state, tenant, id).await
}

/// Crea un testimonio al final de la lista
#[utoipa::path(post, path = "/web/testimonials", tag = "web", security(("keycloak" = [])),
    params(("X-Tenant-Id" = Option<Uuid>, Header)), request_body = TestimonialInput,
    responses((status = 201, body = Data<Testimonial>), (status = 400, body = Problem)))]
async fn create(
    State(state): State<AppState>,
    tenant: TenantContext,
    Body(input): Body<TestimonialInput>,
) -> ApiResult<(StatusCode, Json<Data<Testimonial>>)> {
    tenant.require(Permission::WebWrite)?;
    let sql = "INSERT INTO web_testimonials
                 (author_name, company, location, project_slug, rating, status, id, tenant_id, sort_order)
               SELECT ?, ?, ?, ?, ?, ?, ?, n.id, COALESCE((SELECT MAX(sort_order) + 1 FROM web_testimonials WHERE tenant_id = n.id), 0)
               FROM tenants n WHERE n.id = ?";
    let data = save(&state, &tenant, sql, Id::new(), None, &input).await?;
    Ok((StatusCode::CREATED, Json(Data { data })))
}

/// Reemplaza un testimonio con todos sus idiomas; la foto se conserva
#[utoipa::path(put, path = "/web/testimonials/{id}", tag = "web", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)), request_body = TestimonialInput,
    responses((status = 200, body = Data<Testimonial>), (status = 400, body = Problem), (status = 404, body = Problem)))]
async fn update(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
    Body(input): Body<TestimonialInput>,
) -> ApiResult<Json<Data<Testimonial>>> {
    tenant.require(Permission::WebWrite)?;
    let before = find(&state, &tenant, id).await?.status;
    let sql =
        "UPDATE web_testimonials SET author_name = ?, company = ?, location = ?, project_slug = ?,
                 rating = ?, status = ?
               WHERE id = ? AND tenant_id = ?";
    let data = save(&state, &tenant, sql, id, Some(before), &input).await?;
    Ok(Json(Data { data }))
}

/// Elimina un testimonio
#[utoipa::path(delete, path = "/web/testimonials/{id}", tag = "web", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 204), (status = 404, body = Problem)))]
async fn remove(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::WebWrite)?;
    let before = find(&state, &tenant, id).await?;
    sqlx::query("DELETE FROM web_testimonials WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await?;
    refresh(&state, &before, &tenant);
    Ok(StatusCode::NO_CONTENT)
}

fn refresh(state: &AppState, testimonial: &Testimonial, tenant: &TenantContext) {
    if testimonial.status == TestimonialStatus::Published {
        state.web.changed(tenant.tenant_id, "testimonio");
    }
}

/// Cambia el orden en que se muestran
#[utoipa::path(put, path = "/web/testimonials/order", tag = "web", security(("keycloak" = [])),
    params(("X-Tenant-Id" = Option<Uuid>, Header)), request_body = Order,
    responses((status = 204), (status = 400, body = Problem)))]
async fn reorder(
    State(state): State<AppState>,
    tenant: TenantContext,
    Body(order): Body<Order>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::WebWrite)?;
    let mut tx = state.db.begin().await?;
    let mut current: Vec<Id> =
        sqlx::query_scalar("SELECT id FROM web_testimonials WHERE tenant_id = ? FOR UPDATE")
            .bind(tenant.tenant_id)
            .fetch_all(&mut *tx)
            .await?;
    let mut wanted = order.ids.clone();
    current.sort_by_key(|id| id.0);
    wanted.sort_by_key(|id| id.0);
    if current != wanted {
        return Err(AppError::invalid(
            "La lista debe incluir todos los testimonios una sola vez.",
        ));
    }
    for (position, id) in (0_u32..).zip(&order.ids) {
        sqlx::query("UPDATE web_testimonials SET sort_order = ? WHERE id = ?")
            .bind(position)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    state.web.changed(tenant.tenant_id, "orden de testimonios");
    Ok(StatusCode::NO_CONTENT)
}

/// Sube o reemplaza la foto: PNG, JPG o WebP de hasta 2 MB
#[utoipa::path(put, path = "/web/testimonials/{id}/photo", tag = "web", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    request_body(content = Upload, content_type = "multipart/form-data"),
    responses((status = 200, body = Data<Testimonial>), (status = 400, body = Problem), (status = 404, body = Problem),
              (status = 413, body = Problem)))]
async fn set_photo(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
    form: Form,
) -> ApiResult<Json<Data<Testimonial>>> {
    tenant.require(Permission::WebWrite)?;
    find(&state, &tenant, id).await?;
    let (mime, data) = images::receive(form, MAX_PHOTO).await?;
    let mut tx = state.db.begin().await?;
    sqlx::query(
        "REPLACE INTO web_testimonial_avatars (testimonial_id, mime_type, data) VALUES (?, ?, ?)",
    )
    .bind(id)
    .bind(mime)
    .bind(data)
    .execute(&mut *tx)
    .await?;
    let url = format!(
        "/site/testimonials/{id}/photo?v={}",
        Utc::now().timestamp_millis()
    );
    sqlx::query("UPDATE web_testimonials SET avatar_url = ? WHERE id = ?")
        .bind(url)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let data = find(&state, &tenant, id).await?;
    refresh(&state, &data, &tenant);
    Ok(Json(Data { data }))
}

/// Quita la foto
#[utoipa::path(delete, path = "/web/testimonials/{id}/photo", tag = "web", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 204), (status = 404, body = Problem)))]
async fn remove_photo(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::WebWrite)?;
    let testimonial = find(&state, &tenant, id).await?;
    let mut tx = state.db.begin().await?;
    sqlx::query("DELETE FROM web_testimonial_avatars WHERE testimonial_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE web_testimonials SET avatar_url = NULL WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    refresh(&state, &testimonial, &tenant);
    Ok(StatusCode::NO_CONTENT)
}
