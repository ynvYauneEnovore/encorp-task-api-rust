//! Comentarios del blog: se publican solo después de aprobarlos.

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, MySql, QueryBuilder};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};

use super::{
    WebLocale, email_address,
    limits::ClientIp,
    notice::{self, Arrival},
    spam::{Proof, user_agent},
};
use crate::{
    access::{Permission, TenantContext},
    error::{ApiResult, AppError, Problem},
    http::{Body, Data, Page, Paging, Path, Query, text},
    id::Id,
    notifications::Kind,
    state::AppState,
    text_enum,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(moderate))
        .routes(routes!(reply))
}

pub fn public_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(published, comment))
}

text_enum! {
    pub enum CommentStatus {
        Pending => "pending",
        Approved => "approved",
        Rejected => "rejected",
        Spam => "spam",
    }
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct SiteComment {
    pub id: Id,
    pub parent_id: Option<Id>,
    pub name: String,
    pub content: String,
    pub is_staff_reply: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Deserialize, ToSchema)]
#[schema(as = NewWebComment)]
pub struct NewComment {
    name: String,
    /// No se publica.
    email: String,
    content: String,
    /// Comentario al que responde.
    parent_id: Option<Id>,
    locale: WebLocale,
    #[serde(flatten)]
    proof: Proof,
}

#[derive(Serialize, ToSchema, FromRow)]
#[schema(as = WebComment)]
pub struct Comment {
    pub id: Id,
    pub post_id: Id,
    pub post_title: String,
    pub parent_id: Option<Id>,
    pub parent_name: Option<String>,
    pub parent_content: Option<String>,
    pub name: String,
    pub email: Option<String>,
    pub content: String,
    #[sqlx(try_from = "String")]
    pub locale: WebLocale,
    #[sqlx(try_from = "String")]
    pub status: CommentStatus,
    pub is_staff_reply: bool,
    pub moderated_by_name: Option<String>,
    pub moderated_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CommentFilter {
    /// Solo ese comentario: así lo abren los enlaces de los avisos.
    id: Option<Id>,
    status: Option<CommentStatus>,
    post_id: Option<Id>,
}

#[derive(Deserialize, ToSchema)]
pub struct Moderation {
    status: CommentStatus,
}

#[derive(Deserialize, ToSchema)]
pub struct CommentReply {
    content: String,
}

/// Título de un artículo visible en el sitio y si admite comentarios.
async fn visible_post(state: &AppState, tenant: Id, id: Id) -> ApiResult<(String, bool)> {
    sqlx::query_as(
        "SELECT tr.title, p.comments_open FROM web_posts p
         JOIN web_post_translations tr ON tr.post_id = p.id AND tr.locale = 'es'
         WHERE p.id = ? AND p.tenant_id = ? AND p.status IN ('scheduled', 'published')
           AND p.published_at <= UTC_TIMESTAMP()",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("El artículo no existe.".into()))
}

/// Comentarios aprobados de un artículo
#[utoipa::path(get, path = "/site/posts/{id}/comments", tag = "sitio", params(("id" = Uuid, Path)),
    responses((status = 200, body = Data<Vec<SiteComment>>), (status = 404, body = Problem), (status = 429, body = Problem)))]
async fn published(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Path(id): Path<Id>,
) -> ApiResult<Json<Data<Vec<SiteComment>>>> {
    let tenant = state.web.site()?;
    state.web.reads.check(&ip)?;
    visible_post(&state, tenant, id).await?;
    let data = sqlx::query_as(
        "SELECT id, parent_id, name, content, is_staff_reply, created_at FROM web_comments
         WHERE post_id = ? AND status = 'approved' ORDER BY created_at, id LIMIT 500",
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(Data { data }))
}

/// Comenta un artículo; queda pendiente de aprobación
#[utoipa::path(post, path = "/site/posts/{id}/comments", tag = "sitio", params(("id" = Uuid, Path)),
    request_body = NewComment,
    responses((status = 202), (status = 400, body = Problem), (status = 404, body = Problem), (status = 429, body = Problem)))]
async fn comment(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Path(post): Path<Id>,
    Body(body): Body<NewComment>,
) -> ApiResult<StatusCode> {
    let tenant = state.web.site()?;
    state.web.writes.check(&ip)?;
    let name = text("name", &body.name, 80)?;
    let email = email_address(&body.email)?;
    let content = text("content", &body.content, 2000)?;
    if !state.web.spam.passes(&body.proof, &ip).await? {
        return Ok(StatusCode::ACCEPTED);
    }
    let (title, open) = visible_post(&state, tenant, post).await?;
    if !open {
        return Err(AppError::invalid(
            "Los comentarios están cerrados en este artículo.",
        ));
    }
    if let Some(parent) = body.parent_id {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM web_comments WHERE id = ? AND post_id = ? AND status = 'approved')",
        )
        .bind(parent)
        .bind(post)
        .fetch_one(&state.db)
        .await?;
        if !exists {
            return Err(AppError::invalid(
                "El comentario al que respondes no existe.",
            ));
        }
    }
    let id = Id::new();
    sqlx::query(
        "INSERT INTO web_comments
           (id, tenant_id, post_id, parent_id, name, email, content, locale, ip_hash, user_agent)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(tenant)
    .bind(post)
    .bind(body.parent_id)
    .bind(&name)
    .bind(&email)
    .bind(&content)
    .bind(body.locale.as_str())
    .bind(state.web.spam.fingerprint(&ip))
    .bind(user_agent(&headers))
    .execute(&state.db)
    .await?;
    notice::announce(
        &state,
        tenant,
        Arrival {
            kind: Kind::WebComment,
            link: format!("/web/comments?id={id}"),
            title: format!("Comentario pendiente en «{title}»"),
            details: vec![
                ("Nombre", Some(name.clone())),
                ("Correo", Some(email)),
                ("Comentario", Some(content)),
            ],
            from: name,
        },
    );
    Ok(StatusCode::ACCEPTED)
}

/// Comentarios recibidos, los pendientes primero
#[utoipa::path(get, path = "/web/comments", tag = "web", security(("keycloak" = [])),
    params(Paging, CommentFilter, ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Page<Comment>)))]
async fn list(
    State(state): State<AppState>,
    tenant: TenantContext,
    Query(paging): Query<Paging>,
    Query(filter): Query<CommentFilter>,
) -> ApiResult<Json<Page<Comment>>> {
    tenant.require(Permission::WebModerate)?;
    let conditions = |query: &mut QueryBuilder<MySql>| {
        query
            .push(" WHERE c.tenant_id = ")
            .push_bind(tenant.tenant_id);
        if let Some(id) = filter.id {
            query.push(" AND c.id = ").push_bind(id);
        }
        if let Some(status) = filter.status {
            query.push(" AND c.status = ").push_bind(status.as_str());
        }
        if let Some(post) = filter.post_id {
            query.push(" AND c.post_id = ").push_bind(post);
        }
    };
    let mut count = QueryBuilder::new("SELECT COUNT(*) FROM web_comments c");
    conditions(&mut count);
    let total = count.build_query_scalar().fetch_one(&state.db).await?;
    let mut query = QueryBuilder::new(
        "SELECT c.id, c.post_id, tr.title AS post_title, c.parent_id, r.name AS parent_name,
                r.content AS parent_content, c.name, c.email, c.content, c.locale, c.status, c.is_staff_reply,
                s.full_name AS moderated_by_name, c.moderated_at, c.created_at
         FROM web_comments c
         JOIN web_post_translations tr ON tr.post_id = c.post_id AND tr.locale = 'es'
         LEFT JOIN web_comments r ON r.id = c.parent_id
         LEFT JOIN staff s ON s.id = c.moderated_by",
    );
    conditions(&mut query);
    query
        .push(" ORDER BY c.status = 'pending' DESC, c.created_at DESC, c.id DESC LIMIT ")
        .push_bind(paging.limit())
        .push(" OFFSET ")
        .push_bind(paging.offset());
    let data = query.build_query_as().fetch_all(&state.db).await?;
    let meta = paging.meta(total);
    Ok(Json(Page { data, meta }))
}

/// Aprueba, rechaza o marca como spam
#[utoipa::path(patch, path = "/web/comments/{id}", tag = "web", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)), request_body = Moderation,
    responses((status = 204), (status = 404, body = Problem)))]
async fn moderate(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
    Body(body): Body<Moderation>,
) -> ApiResult<StatusCode> {
    tenant.require(Permission::WebModerate)?;
    let result = sqlx::query(
        "UPDATE web_comments SET status = ?, moderated_by = ?, moderated_at = UTC_TIMESTAMP()
         WHERE id = ? AND tenant_id = ?",
    )
    .bind(body.status.as_str())
    .bind(tenant.staff_id)
    .bind(id)
    .bind(tenant.tenant_id)
    .execute(&state.db)
    .await?;
    if result.rows_affected() == 0 {
        return Err(AppError::NotFound("El comentario no existe.".into()));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Responde en público como parte del equipo; aprueba el comentario si estaba pendiente
#[utoipa::path(post, path = "/web/comments/{id}/reply", tag = "web", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)), request_body = CommentReply,
    responses((status = 201, body = Data<SiteComment>), (status = 404, body = Problem), (status = 409, body = Problem)))]
async fn reply(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
    Body(body): Body<CommentReply>,
) -> ApiResult<(StatusCode, Json<Data<SiteComment>>)> {
    tenant.require(Permission::WebModerate)?;
    let mut tx = state.db.begin().await?;
    let status: String = sqlx::query_scalar(
        "SELECT status FROM web_comments WHERE id = ? AND tenant_id = ? FOR UPDATE",
    )
    .bind(id)
    .bind(tenant.tenant_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound("El comentario no existe.".into()))?;
    if [
        CommentStatus::Rejected.as_str(),
        CommentStatus::Spam.as_str(),
    ]
    .contains(&status.as_str())
    {
        return Err(AppError::Conflict(
            "comment_rejected",
            "No se puede responder a un comentario rechazado.".into(),
        ));
    }
    sqlx::query(
        "UPDATE web_comments SET status = 'approved', moderated_by = ?, moderated_at = UTC_TIMESTAMP()
         WHERE id = ? AND status = 'pending'",
    )
    .bind(tenant.staff_id)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    let reply = Id::new();
    sqlx::query(
        "INSERT INTO web_comments
           (id, tenant_id, post_id, parent_id, name, content, locale, status, is_staff_reply, moderated_by, moderated_at)
         SELECT ?, tenant_id, post_id, id, LEFT(?, 80), ?, locale, 'approved', 1, ?, UTC_TIMESTAMP()
         FROM web_comments WHERE id = ?",
    )
    .bind(reply)
    .bind(&tenant.staff_name)
    .bind(text("content", &body.content, 2000)?)
    .bind(tenant.staff_id)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    let data = sqlx::query_as(
        "SELECT id, parent_id, name, content, is_staff_reply, created_at FROM web_comments WHERE id = ?",
    )
    .bind(reply)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(Data { data })))
}
