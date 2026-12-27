mod email;

use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, MySql, QueryBuilder, types::Json as JsonText};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    access::{Actor, Permission},
    auth::CurrentUser,
    error::{ApiResult, AppError, Problem},
    http::{Data, Page, Paging, Path, Query},
    id::Id,
    preferences::Locale,
    push::{Message, PushEvent},
    staff,
    state::AppState,
    tasks::Task,
    text_enum,
    web::notice::Arrival,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(summary))
        .routes(routes!(read_all))
        .routes(routes!(read))
        .routes(routes!(mark_seen))
}

text_enum! {
    pub enum Kind {
        Assigned => "ASSIGNED",
        StatusChanged => "STATUS_CHANGED",
        Comment => "COMMENT",
        Mention => "MENTION",
        ClosedByCommit => "CLOSED_BY_COMMIT",
        WebMessage => "WEB_MESSAGE",
        WebComment => "WEB_COMMENT",
    }
}

text_enum! {
    /// Bandejas que recuerdan hasta dónde miró la persona.
    pub enum Channel {
        Activity => "activity",
        Inbox => "inbox",
    }
}

#[derive(Serialize, ToSchema, FromRow)]
pub struct Notification {
    pub id: Id,
    /// Organización de donde viene: la bandeja reúne los avisos de todas las tuyas.
    pub tenant_id: Option<Id>,
    #[sqlx(rename = "type", try_from = "String")]
    #[serde(rename = "type")]
    pub kind: Kind,
    pub actor_name: Option<String>,
    pub task_id: Option<Id>,
    pub project_id: Option<Id>,
    #[schema(example = "WEB-12")]
    pub task_ref: Option<String>,
    pub task_title: Option<String>,
    /// Detalle según el tipo: `from` y `to`, `excerpt` o `link`.
    #[schema(value_type = Option<Object>)]
    pub meta: Option<JsonText<Value>>,
    pub read_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// Avisa de algo que llegó desde el sitio a quienes pueden atenderlo.
pub async fn notify_web(state: &AppState, tenant: Id, permission: Permission, arrival: &Arrival) {
    if let Err(error) = deliver_web(state, tenant, permission, arrival).await {
        tracing::error!(%error, "no se pudo registrar el aviso del sitio");
    }
}

async fn deliver_web(
    state: &AppState,
    tenant: Id,
    permission: Permission,
    arrival: &Arrival,
) -> sqlx::Result<()> {
    let recipients: Vec<Id> = sqlx::query_scalar(
        "SELECT m.staff_id FROM memberships m
         WHERE m.tenant_id = ? AND m.is_active = 1
           AND (m.role = 'ADMIN' OR EXISTS (SELECT 1 FROM membership_permissions p
                                            WHERE p.membership_id = m.id AND p.permission = ?))",
    )
    .bind(tenant)
    .bind(permission.as_str())
    .fetch_all(&state.db)
    .await?;
    for staff in recipients {
        sqlx::query(
            "INSERT INTO notifications (id, recipient_staff_id, actor_name, type, task_ref, task_title, meta)
             VALUES (?, ?, ?, ?, 'WEB', LEFT(?, 200), ?)",
        )
        .bind(Id::new())
        .bind(staff)
        .bind(&arrival.from)
        .bind(arrival.kind.as_str())
        .bind(&arrival.title)
        .bind(JsonText(json!({ "link": arrival.link, "tenant_id": tenant })))
        .execute(&state.db)
        .await?;
        let payload = json!({ "type": arrival.kind, "link": arrival.link });
        state.realtime.staff(staff, "notification", payload).await;
    }
    Ok(())
}

#[derive(Serialize, ToSchema)]
pub struct Summary {
    pub unread: i64,
    /// Sin leer y llegadas después de la última vez que se abrió la bandeja.
    pub unseen: i64,
    pub activity_seen_at: Option<DateTime<Utc>>,
    pub inbox_seen_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct NotificationFilter {
    /// Solo las que no se leyeron.
    #[serde(default)]
    unread: bool,
}

#[derive(FromRow)]
struct Recipient {
    id: Id,
    email: String,
    email_notifications: bool,
    #[sqlx(try_from = "String")]
    locale: Locale,
}

/// Avisa de algo ocurrido en una tarea a las membresías indicadas. Se omiten
/// quien lo hizo, los inactivos y quienes no pueden ver la tarea.
///
/// No devuelve error: lo que originó el aviso ya quedó guardado.
pub async fn notify(
    state: &AppState,
    actor: &Actor,
    kind: Kind,
    task: &Task,
    members: &[Id],
    meta: Value,
) {
    if members.is_empty() {
        return;
    }
    if let Err(error) = deliver(state, actor, kind, task, members, meta).await {
        tracing::error!(%error, kind = kind.as_str(), "no se pudo registrar el aviso");
    }
}

async fn deliver(
    state: &AppState,
    actor: &Actor,
    kind: Kind,
    task: &Task,
    members: &[Id],
    meta: Value,
) -> sqlx::Result<()> {
    let mut query = QueryBuilder::<MySql>::new(
        "SELECT DISTINCT s.id, s.email, COALESCE(p.email_notifications, 1) AS email_notifications,
                COALESCE(p.locale, 'es') AS locale
         FROM memberships m
         JOIN staff s ON s.id = m.staff_id
         LEFT JOIN user_preferences p ON p.staff_id = s.id
         WHERE m.is_active = 1 AND m.tenant_id = ",
    );
    query.push_bind(actor.tenant_id).push(" AND m.id IN (");
    let mut ids = query.separated(", ");
    for id in members {
        ids.push_bind(*id);
    }
    query
        .push(") AND (m.role IN ('ADMIN', 'MANAGER') OR m.id = ")
        .push_bind(task.assigned_membership_id)
        .push(" OR EXISTS (SELECT 1 FROM project_assignments a WHERE a.membership_id = m.id AND a.project_id = ")
        .push_bind(task.project_id)
        .push("))");
    if let Some(staff) = actor.staff_id {
        query.push(" AND s.id <> ").push_bind(staff);
    }
    let recipients: Vec<Recipient> = query.build_query_as().fetch_all(&state.db).await?;

    for recipient in &recipients {
        sqlx::query(
            "INSERT INTO notifications (id, recipient_staff_id, actor_staff_id, actor_name, type, task_id,
                                        project_id, task_ref, task_title, meta)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(Id::new())
        .bind(recipient.id)
        .bind(actor.staff_id)
        .bind(&actor.name)
        .bind(kind.as_str())
        .bind(task.id)
        .bind(task.project_id)
        .bind(&task.reference)
        .bind(&task.title)
        .bind(JsonText(&meta))
        .execute(&state.db)
        .await?;
        let payload = json!({ "type": kind, "task_id": task.id });
        state
            .realtime
            .staff(recipient.id, "notification", payload)
            .await;
    }

    for locale in [Locale::Es, Locale::En] {
        let staff = recipients
            .iter()
            .filter(|recipient| recipient.locale == locale)
            .map(|recipient| recipient.id)
            .collect();
        let message = Message {
            event: PushEvent::TaskMine,
            title: email::headline(locale, kind, &actor.name, &task.reference),
            body: task.title.clone(),
            data: json!({ "screen": "task", "task_id": task.id, "project_id": task.project_id }),
        };
        state.push.send(&state.db, staff, message);
    }

    let link = format!(
        "{}/tasks/{}?tenant={}",
        state.app_url, task.id, actor.tenant_id
    );
    let content = email::Content {
        kind,
        actor: &actor.name,
        reference: &task.reference,
        title: &task.title,
        detail: meta["excerpt"].as_str(),
        link: &link,
    };
    let emails: Vec<_> = recipients
        .into_iter()
        .filter(|r| state.mailer.enabled() && r.email_notifications)
        .filter_map(|r| email::build(r.email, r.locale, &content))
        .collect();
    if !emails.is_empty() {
        let mailer = state.mailer.clone();
        // El servidor de correo puede tardar: la respuesta no lo espera.
        tokio::spawn(async move {
            for email in emails {
                mailer.send(email).await;
            }
        });
    }
    Ok(())
}

/// Mis avisos, los más recientes primero
#[utoipa::path(get, path = "/me/notifications", tag = "avisos", security(("keycloak" = [])),
    params(Paging, NotificationFilter), responses((status = 200, body = Page<Notification>)))]
async fn list(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(paging): Query<Paging>,
    Query(filter): Query<NotificationFilter>,
) -> ApiResult<Json<Page<Notification>>> {
    let staff = staff::require(&state.db, &user).await?;
    let total = sqlx::query_scalar(
        "SELECT COUNT(*) FROM notifications WHERE recipient_staff_id = ? AND (NOT ? OR read_at IS NULL)",
    )
    .bind(staff.id)
    .bind(filter.unread)
    .fetch_one(&state.db)
    .await?;
    let data = sqlx::query_as(
        "SELECT n.id, COALESCE(p.tenant_id, JSON_VALUE(n.meta, '$.tenant_id')) AS tenant_id, n.type, n.actor_name,
                n.task_id, n.project_id, n.task_ref, n.task_title, n.meta, n.read_at, n.created_at
         FROM notifications n LEFT JOIN projects p ON p.id = n.project_id
         WHERE n.recipient_staff_id = ? AND (NOT ? OR n.read_at IS NULL)
         ORDER BY n.created_at DESC, n.id DESC LIMIT ? OFFSET ?",
    )
    .bind(staff.id)
    .bind(filter.unread)
    .bind(paging.limit())
    .bind(paging.offset())
    .fetch_all(&state.db)
    .await?;
    Ok(Json(Page {
        data,
        meta: paging.meta(total),
    }))
}

/// Cuántos avisos tengo pendientes y hasta dónde miré cada bandeja
#[utoipa::path(get, path = "/me/notifications/summary", tag = "avisos", security(("keycloak" = [])),
    responses((status = 200, body = Data<Summary>)))]
async fn summary(
    State(state): State<AppState>,
    user: CurrentUser,
) -> ApiResult<Json<Data<Summary>>> {
    let staff = staff::require(&state.db, &user).await?;
    let cursors: Vec<(String, DateTime<Utc>)> =
        sqlx::query_as("SELECT channel, seen_at FROM notification_cursors WHERE staff_id = ?")
            .bind(staff.id)
            .fetch_all(&state.db)
            .await?;
    let seen = |channel: Channel| {
        cursors
            .iter()
            .find(|(name, _)| name == channel.as_str())
            .map(|(_, at)| *at)
    };
    let inbox_seen_at = seen(Channel::Inbox);
    let (unread, unseen) = sqlx::query_as(
        "SELECT COUNT(*), COUNT(IF(? IS NULL OR created_at > ?, 1, NULL))
         FROM notifications WHERE recipient_staff_id = ? AND read_at IS NULL",
    )
    .bind(inbox_seen_at)
    .bind(inbox_seen_at)
    .bind(staff.id)
    .fetch_one(&state.db)
    .await?;
    let data = Summary {
        unread,
        unseen,
        activity_seen_at: seen(Channel::Activity),
        inbox_seen_at,
    };
    Ok(Json(Data { data }))
}

/// Marca un aviso como leído
#[utoipa::path(put, path = "/me/notifications/{id}/read", tag = "avisos", security(("keycloak" = [])),
    params(("id" = Uuid, Path)), responses((status = 204), (status = 404, body = Problem)))]
async fn read(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Id>,
) -> ApiResult<StatusCode> {
    let staff = staff::require(&state.db, &user).await?;
    let found: Option<i32> =
        sqlx::query_scalar("SELECT 1 FROM notifications WHERE id = ? AND recipient_staff_id = ?")
            .bind(id)
            .bind(staff.id)
            .fetch_optional(&state.db)
            .await?;
    if found.is_none() {
        return Err(AppError::NotFound("El aviso no existe.".into()));
    }
    sqlx::query("UPDATE notifications SET read_at = NOW() WHERE id = ? AND read_at IS NULL")
        .bind(id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Marca todos mis avisos como leídos
#[utoipa::path(put, path = "/me/notifications/read", tag = "avisos", security(("keycloak" = [])),
    responses((status = 204)))]
async fn read_all(State(state): State<AppState>, user: CurrentUser) -> ApiResult<StatusCode> {
    let staff = staff::require(&state.db, &user).await?;
    sqlx::query(
        "UPDATE notifications SET read_at = NOW() WHERE recipient_staff_id = ? AND read_at IS NULL",
    )
    .bind(staff.id)
    .execute(&state.db)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Recuerda que acabo de mirar una bandeja: `activity` o `inbox`
#[utoipa::path(put, path = "/me/notifications/seen/{channel}", tag = "avisos", security(("keycloak" = [])),
    params(("channel" = Channel, Path)), responses((status = 204), (status = 400, body = Problem)))]
async fn mark_seen(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(channel): Path<Channel>,
) -> ApiResult<StatusCode> {
    let staff = staff::require(&state.db, &user).await?;
    sqlx::query(
        "REPLACE INTO notification_cursors (staff_id, channel, seen_at) VALUES (?, ?, NOW())",
    )
    .bind(staff.id)
    .bind(channel.as_str())
    .execute(&state.db)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
