//! Mensajes del formulario de contacto.

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, FromRow, MySql, QueryBuilder};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};

use super::{
    WebLocale, email, email_address,
    limits::ClientIp,
    notice::{self, Arrival},
    optional, outbox,
    spam::{Proof, user_agent},
};
use crate::{
    access::{Permission, TenantContext},
    error::{ApiResult, AppError, Problem},
    http::{Body, Data, Page, Paging, Path, Query, nullable, text},
    id::Id,
    notifications::Kind,
    state::AppState,
    text_enum,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(summary))
        .routes(routes!(team))
        .routes(routes!(list))
        .routes(routes!(update))
        .routes(routes!(reply))
}

pub fn public_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(contact))
}

text_enum! {
    pub enum MessageStatus {
        New => "new",
        Read => "read",
        Replied => "replied",
        Archived => "archived",
        Spam => "spam",
    }
}

#[derive(Deserialize, ToSchema)]
pub struct NewMessage {
    name: String,
    company: Option<String>,
    email: Option<String>,
    phone: Option<String>,
    service: Option<String>,
    message: Option<String>,
    locale: WebLocale,
    /// Página desde la que se escribió.
    source_page: Option<String>,
    #[serde(default)]
    opened_whatsapp: bool,
    /// Aceptación de la política de privacidad: obligatoria.
    consent: bool,
    #[serde(flatten)]
    proof: Proof,
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct Message {
    pub id: Id,
    pub name: String,
    pub company: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub service: Option<String>,
    pub message: Option<String>,
    #[sqlx(try_from = "String")]
    pub locale: WebLocale,
    pub source_page: Option<String>,
    pub opened_whatsapp: bool,
    #[sqlx(try_from = "String")]
    pub status: MessageStatus,
    /// Persona del equipo que lo atiende.
    pub assigned_to: Option<Id>,
    pub assigned_name: Option<String>,
    pub internal_notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub replied_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MessageFilter {
    /// Solo ese mensaje: así lo abren los enlaces de los avisos.
    id: Option<Id>,
    status: Option<MessageStatus>,
    /// Busca en los datos de contacto y el texto.
    q: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct MessagePatch {
    status: Option<MessageStatus>,
    #[serde(default, deserialize_with = "nullable")]
    #[schema(value_type = Option<Id>)]
    assigned_to: Option<Option<Id>>,
    #[serde(default, deserialize_with = "nullable")]
    #[schema(value_type = Option<String>)]
    internal_notes: Option<Option<String>>,
}

#[derive(Deserialize, ToSchema)]
pub struct MessageReply {
    subject: String,
    content: String,
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct WebSummary {
    pub new_messages: i64,
    pub pending_comments: i64,
    pub draft_posts: i64,
    pub scheduled_posts: i64,
    pub published_posts: i64,
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct Teammate {
    pub id: Id,
    pub full_name: String,
    pub avatar_url: Option<String>,
}

const SELECT: &str = "SELECT m.id, m.name, m.company, m.email, m.phone, m.service, m.message, m.locale, m.source_page,
        m.opened_whatsapp, m.status, m.assigned_to, s.full_name AS assigned_name, m.internal_notes,
        m.created_at, m.replied_at
     FROM web_contact_messages m LEFT JOIN staff s ON s.id = m.assigned_to";

fn phone(value: String) -> ApiResult<String> {
    let digits = value.chars().filter(char::is_ascii_digit).count();
    let valid = value
        .chars()
        .all(|c| c.is_ascii_digit() || " +().-".contains(c));
    if !valid || !(6..=15).contains(&digits) {
        return Err(AppError::invalid("El teléfono no es válido."));
    }
    Ok(value)
}

/// Escribe al equipo desde el sitio
#[utoipa::path(post, path = "/site/messages", tag = "sitio", request_body = NewMessage,
    responses((status = 202), (status = 400, body = Problem), (status = 429, body = Problem)))]
async fn contact(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Body(body): Body<NewMessage>,
) -> ApiResult<StatusCode> {
    let tenant = state.web.site()?;
    state.web.writes.check(&ip)?;
    if !body.consent {
        return Err(AppError::invalid(
            "Debes aceptar la política de privacidad.",
        ));
    }
    let name = text("name", &body.name, 120)?;
    let company = optional("company", body.company.as_ref(), 160)?;
    let email = optional("email", body.email.as_ref(), 160)?
        .map(|email| email_address(&email))
        .transpose()?;
    let phone = optional("phone", body.phone.as_ref(), 25)?
        .map(phone)
        .transpose()?;
    let service = optional("service", body.service.as_ref(), 120)?;
    let message = optional("message", body.message.as_ref(), 800)?;
    let page = optional("source_page", body.source_page.as_ref(), 255)?;
    if !state.web.spam.passes(&body.proof, &ip).await? {
        return Ok(StatusCode::ACCEPTED);
    }
    let id = Id::new();
    sqlx::query(
        "INSERT INTO web_contact_messages
           (id, tenant_id, name, company, email, phone, service, message, locale, source_page, opened_whatsapp,
            consent, ip_hash, user_agent)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
    )
    .bind(id)
    .bind(tenant)
    .bind(&name)
    .bind(&company)
    .bind(&email)
    .bind(&phone)
    .bind(&service)
    .bind(&message)
    .bind(body.locale.as_str())
    .bind(&page)
    .bind(body.opened_whatsapp)
    .bind(state.web.spam.fingerprint(&ip))
    .bind(user_agent(&headers))
    .execute(&state.db)
    .await?;
    if let Some(to) = email.clone() {
        let (name, service) = (name.clone(), service.clone());
        outbox::thank(&state, tenant, id, to, body.locale, name, service);
    }
    notice::announce(
        &state,
        tenant,
        Arrival {
            kind: Kind::WebMessage,
            link: format!("/web/messages?id={id}"),
            title: match &service {
                Some(service) => format!("Nuevo mensaje sobre {service}"),
                None => "Nuevo mensaje desde la web".into(),
            },
            details: vec![
                ("Nombre", Some(name.clone())),
                ("Empresa", company),
                ("Correo", email),
                ("Teléfono", phone),
                ("Servicio", service),
                ("Mensaje", message),
                ("Página", page),
            ],
            from: name,
        },
    );
    Ok(StatusCode::ACCEPTED)
}

/// Lo que espera atención
#[utoipa::path(get, path = "/web/summary", tag = "web", security(("keycloak" = [])),
    params(("X-Tenant-Id" = Option<Uuid>, Header)), responses((status = 200, body = Data<WebSummary>)))]
async fn summary(
    State(state): State<AppState>,
    tenant: TenantContext,
) -> ApiResult<Json<Data<WebSummary>>> {
    tenant.require(Permission::WebRead)?;
    let data = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM web_contact_messages m WHERE m.tenant_id = t.id AND m.status = 'new') AS new_messages,
                (SELECT COUNT(*) FROM web_comments c WHERE c.tenant_id = t.id AND c.status = 'pending') AS pending_comments,
                (SELECT COUNT(*) FROM web_posts p WHERE p.tenant_id = t.id AND p.status = 'draft') AS draft_posts,
                (SELECT COUNT(*) FROM web_posts p WHERE p.tenant_id = t.id AND p.status = 'scheduled') AS scheduled_posts,
                (SELECT COUNT(*) FROM web_posts p WHERE p.tenant_id = t.id AND p.status = 'published') AS published_posts
         FROM tenants t WHERE t.id = ?",
    )
    .bind(tenant.tenant_id)
    .fetch_one(&state.db)
    .await?;
    Ok(Json(Data { data }))
}

/// Personas a las que se puede asignar un mensaje
#[utoipa::path(get, path = "/web/team", tag = "web", security(("keycloak" = [])),
    params(("X-Tenant-Id" = Option<Uuid>, Header)), responses((status = 200, body = Data<Vec<Teammate>>)))]
async fn team(
    State(state): State<AppState>,
    tenant: TenantContext,
) -> ApiResult<Json<Data<Vec<Teammate>>>> {
    tenant.require(Permission::WebRead)?;
    let data = sqlx::query_as(
        "SELECT s.id, s.full_name, s.avatar_url FROM memberships m JOIN staff s ON s.id = m.staff_id
         WHERE m.tenant_id = ? AND m.is_active = 1 ORDER BY s.full_name, s.id",
    )
    .bind(tenant.tenant_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(Data { data }))
}

/// Mensajes recibidos, los nuevos primero
#[utoipa::path(get, path = "/web/messages", tag = "web", security(("keycloak" = [])),
    params(Paging, MessageFilter, ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Page<Message>)))]
async fn list(
    State(state): State<AppState>,
    tenant: TenantContext,
    Query(paging): Query<Paging>,
    Query(filter): Query<MessageFilter>,
) -> ApiResult<Json<Page<Message>>> {
    tenant.require(Permission::WebRead)?;
    let conditions = |query: &mut QueryBuilder<MySql>| {
        query
            .push(" WHERE m.tenant_id = ")
            .push_bind(tenant.tenant_id);
        if let Some(id) = filter.id {
            query.push(" AND m.id = ").push_bind(id);
        }
        if let Some(status) = filter.status {
            query.push(" AND m.status = ").push_bind(status.as_str());
        }
        if let Some(q) = filter.q.as_deref().filter(|q| !q.trim().is_empty()) {
            query
                .push(" AND LOCATE(")
                .push_bind(q.trim().to_owned())
                .push(", CONCAT_WS(' ', m.name, m.company, m.email, m.phone, m.message)) > 0");
        }
    };
    let mut count = QueryBuilder::new("SELECT COUNT(*) FROM web_contact_messages m");
    conditions(&mut count);
    let total = count.build_query_scalar().fetch_one(&state.db).await?;
    let mut query = QueryBuilder::new(SELECT);
    conditions(&mut query);
    query
        .push(" ORDER BY m.status = 'new' DESC, m.created_at DESC, m.id DESC LIMIT ")
        .push_bind(paging.limit())
        .push(" OFFSET ")
        .push_bind(paging.offset());
    let data = query.build_query_as().fetch_all(&state.db).await?;
    let meta = paging.meta(total);
    Ok(Json(Page { data, meta }))
}

async fn find(state: &AppState, tenant: &TenantContext, id: Id) -> ApiResult<Message> {
    sqlx::query_as(AssertSqlSafe(format!(
        "{SELECT} WHERE m.id = ? AND m.tenant_id = ?"
    )))
    .bind(id)
    .bind(tenant.tenant_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("El mensaje no existe.".into()))
}

/// Cambia el estado, la persona asignada o las notas internas
#[utoipa::path(patch, path = "/web/messages/{id}", tag = "web", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)), request_body = MessagePatch,
    responses((status = 200, body = Data<Message>), (status = 400, body = Problem), (status = 404, body = Problem)))]
async fn update(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
    Body(patch): Body<MessagePatch>,
) -> ApiResult<Json<Data<Message>>> {
    tenant.require(Permission::WebWrite)?;
    let current = find(&state, &tenant, id).await?;
    if let Some(Some(staff)) = patch.assigned_to {
        let member: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM memberships WHERE staff_id = ? AND tenant_id = ? AND is_active = 1)",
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
    let notes = match patch.internal_notes {
        Some(notes) => optional("internal_notes", notes.as_ref(), 5000)?,
        None => current.internal_notes,
    };
    let status = patch.status.unwrap_or(current.status);
    let replied_at = current
        .replied_at
        .or_else(|| (status == MessageStatus::Replied).then(Utc::now));
    sqlx::query(
        "UPDATE web_contact_messages SET status = ?, replied_at = ?, assigned_to = ?, internal_notes = ? WHERE id = ?",
    )
    .bind(status.as_str())
    .bind(replied_at)
    .bind(patch.assigned_to.unwrap_or(current.assigned_to))
    .bind(notes)
    .bind(id)
    .execute(&state.db)
    .await?;
    let data = find(&state, &tenant, id).await?;
    Ok(Json(Data { data }))
}

/// Responde por correo a quien escribió
#[utoipa::path(post, path = "/web/messages/{id}/reply", tag = "web", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)), request_body = MessageReply,
    responses((status = 200, body = Data<Message>), (status = 404, body = Problem), (status = 409, body = Problem),
              (status = 502, body = Problem)))]
async fn reply(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
    Body(body): Body<MessageReply>,
) -> ApiResult<Json<Data<Message>>> {
    tenant.require(Permission::WebWrite)?;
    let subject = body.subject.split_whitespace().collect::<Vec<_>>();
    let subject = text("subject", &subject.join(" "), 150)?;
    let content = text("content", &body.content, 5000)?;
    let message = find(&state, &tenant, id).await?;
    let to = message
        .email
        .ok_or_else(|| AppError::Conflict("no_email", "Esta persona no dejó un correo.".into()))?;
    let from = state.web.outbox.from.clone();
    let from = from.filter(|_| state.mailer.enabled()).ok_or_else(|| {
        AppError::Conflict(
            "mail_not_configured",
            "El correo no está configurado: falta WEB_REPLY_FROM o SMTP_HOST.".into(),
        )
    })?;
    let email = email::reply(
        (from, &state.web.brand),
        to,
        message.locale,
        &message.name,
        (subject, &content),
        message.message.as_deref(),
    );
    if !outbox::deliver(&state, tenant.tenant_id, id, &message.name, email).await? {
        return Err(AppError::Upstream(
            "mail_rejected",
            "El servidor de correo no aceptó la respuesta. No se envió.".into(),
        ));
    }
    sqlx::query(
        "UPDATE web_contact_messages SET status = 'replied', replied_at = COALESCE(replied_at, UTC_TIMESTAMP())
         WHERE id = ?",
    )
    .bind(id)
    .execute(&state.db)
    .await?;
    let data = find(&state, &tenant, id).await?;
    Ok(Json(Data { data }))
}

#[cfg(test)]
mod tests {
    use super::phone;

    #[test]
    fn phones_need_digits() {
        for value in ["+591 700 00000", "(3) 333-4444", "70000000"] {
            assert!(phone(value.into()).is_ok(), "{value}");
        }
        for value in ["12345", "+-+-+-+-", "llámame 761", "1234567890123456"] {
            assert!(phone(value.into()).is_err(), "{value}");
        }
    }
}
