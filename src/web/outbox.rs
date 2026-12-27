//! Correos enviados a quienes escribieron desde el sitio.

use std::{sync::Arc, time::Duration};

use axum::{Json, extract::State};
use chrono::{DateTime, Utc};
use lettre::message::Mailbox;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, MySql, QueryBuilder};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};

use super::{WebLocale, email, limits::RateLimiter};
use crate::{
    access::{Permission, TenantContext},
    error::{ApiResult, AppError, Problem},
    http::{Data, Page, Paging, Path, Query},
    id::Id,
    mail::Email,
    state::AppState,
    text_enum,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(get))
}

text_enum! {
    pub enum DeliveryStatus {
        Sent => "sent",
        Failed => "failed",
    }
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct SentEmail {
    pub id: Id,
    pub message_id: Option<Id>,
    pub from_address: String,
    pub to_name: String,
    pub to_email: String,
    pub subject: String,
    #[sqlx(try_from = "String")]
    pub status: DeliveryStatus,
    pub created_at: DateTime<Utc>,
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct SentEmailDetail {
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub email: SentEmail,
    pub html: String,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SentFilter {
    message_id: Option<Id>,
    /// Busca en el nombre, el correo y el asunto.
    q: Option<String>,
}

/// Remitente y topes de los agradecimientos automáticos. Cualquiera puede escribir en el
/// formulario un correo ajeno: por eso hay un máximo por dirección y otro en total.
#[derive(Clone)]
pub struct Outbox {
    pub from: Option<Mailbox>,
    per_address: Arc<RateLimiter>,
    total: Arc<RateLimiter>,
}

impl Outbox {
    pub fn new(from: Option<Mailbox>) -> Self {
        let hour = Duration::from_secs(3600);
        Self {
            from,
            per_address: Arc::new(RateLimiter::new(1, 24 * hour)),
            total: Arc::new(RateLimiter::new(30, hour)),
        }
    }

    fn may_thank(&self, address: &str) -> bool {
        self.per_address.allow(&address.to_lowercase()) && self.total.allow("")
    }
}

/// Envía un correo y lo registra. Devuelve si el servidor lo aceptó.
pub async fn deliver(
    state: &AppState,
    tenant: Id,
    message: Id,
    name: &str,
    email: Email,
) -> ApiResult<bool> {
    let from = email.from.as_ref().map(Mailbox::to_string);
    let (to, subject, html) = (email.to.clone(), email.subject.clone(), email.html.clone());
    let sent = state.mailer.send(email).await;
    let status = if sent {
        DeliveryStatus::Sent
    } else {
        DeliveryStatus::Failed
    };
    sqlx::query(
        "INSERT INTO web_sent_emails
           (id, tenant_id, message_id, from_address, to_name, to_email, subject, html, status)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Id::new())
    .bind(tenant)
    .bind(message)
    .bind(from.unwrap_or_default())
    .bind(name)
    .bind(to)
    .bind(subject)
    .bind(html)
    .bind(status.as_str())
    .execute(&state.db)
    .await?;
    Ok(sent)
}

/// Agradece por correo a quien escribió, sin hacerle esperar.
pub fn thank(
    state: &AppState,
    tenant: Id,
    message: Id,
    to: String,
    locale: WebLocale,
    name: String,
    service: Option<String>,
) {
    let outbox = &state.web.outbox;
    let Some(from) = outbox.from.clone().filter(|_| state.mailer.enabled()) else {
        return;
    };
    if !outbox.may_thank(&to) {
        tracing::warn!("agradecimiento omitido: se alcanzó el máximo");
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        let email = email::thanks(
            (from, &state.web.brand),
            to,
            locale,
            message,
            &name,
            service.as_deref(),
        );
        if let Err(error) = deliver(&state, tenant, message, &name, email).await {
            tracing::error!(%error, "no se pudo registrar el agradecimiento");
        }
    });
}

/// Correos enviados, los más recientes primero
#[utoipa::path(get, path = "/web/sent-emails", tag = "web", security(("keycloak" = [])),
    params(Paging, SentFilter, ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Page<SentEmail>)))]
async fn list(
    State(state): State<AppState>,
    tenant: TenantContext,
    Query(paging): Query<Paging>,
    Query(filter): Query<SentFilter>,
) -> ApiResult<Json<Page<SentEmail>>> {
    tenant.require(Permission::WebRead)?;
    let conditions = |query: &mut QueryBuilder<MySql>| {
        query
            .push(" FROM web_sent_emails WHERE tenant_id = ")
            .push_bind(tenant.tenant_id);
        if let Some(message) = filter.message_id {
            query.push(" AND message_id = ").push_bind(message);
        }
        if let Some(q) = filter.q.as_deref().filter(|q| !q.trim().is_empty()) {
            query
                .push(" AND LOCATE(")
                .push_bind(q.trim().to_owned())
                .push(", CONCAT_WS(' ', to_name, to_email, subject)) > 0");
        }
    };
    let mut count = QueryBuilder::new("SELECT COUNT(*)");
    conditions(&mut count);
    let total = count.build_query_scalar().fetch_one(&state.db).await?;
    let mut query = QueryBuilder::new(
        "SELECT id, message_id, from_address, to_name, to_email, subject, status, created_at",
    );
    conditions(&mut query);
    query
        .push(" ORDER BY created_at DESC, id DESC LIMIT ")
        .push_bind(paging.limit())
        .push(" OFFSET ")
        .push_bind(paging.offset());
    let data = query.build_query_as().fetch_all(&state.db).await?;
    let meta = paging.meta(total);
    Ok(Json(Page { data, meta }))
}

/// Un correo enviado con su contenido
#[utoipa::path(get, path = "/web/sent-emails/{id}", tag = "web", security(("keycloak" = [])),
    params(("id" = Uuid, Path), ("X-Tenant-Id" = Option<Uuid>, Header)),
    responses((status = 200, body = Data<SentEmailDetail>), (status = 404, body = Problem)))]
async fn get(
    State(state): State<AppState>,
    tenant: TenantContext,
    Path(id): Path<Id>,
) -> ApiResult<Json<Data<SentEmailDetail>>> {
    tenant.require(Permission::WebRead)?;
    let data: SentEmailDetail = sqlx::query_as(
        "SELECT id, message_id, from_address, to_name, to_email, subject, status, created_at, html
         FROM web_sent_emails WHERE id = ? AND tenant_id = ?",
    )
    .bind(id)
    .bind(tenant.tenant_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("El correo no existe.".into()))?;
    Ok(Json(Data { data }))
}
