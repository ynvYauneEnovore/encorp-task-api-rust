//! Avisos en vivo por Socket.IO. Llevan identificadores y no contenido: cada
//! cliente vuelve a pedir por HTTP lo que le está permitido ver.

use std::{collections::BTreeMap, sync::Arc};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use socketioxide::{
    SocketIo,
    extract::{AckSender, SocketRef, State, TryData},
    layer::SocketIoLayer,
};
use sqlx::MySqlPool;

use crate::{
    access::TenantContext,
    auth::{CurrentUser, TokenVerifier},
    error::{ApiResult, AppError},
    id::Id,
    staff, tasks,
};

#[derive(Clone)]
struct Context {
    db: MySqlPool,
    verifier: Arc<TokenVerifier>,
}

#[derive(Clone)]
pub struct Realtime {
    io: SocketIo,
    layer: SocketIoLayer,
}

/// Quién está detrás de una conexión.
#[derive(Clone)]
struct Session {
    user: CurrentUser,
    viewer: Viewer,
}

#[derive(Clone, Serialize)]
struct Viewer {
    staff_id: Id,
    name: String,
    avatar_url: Option<String>,
}

#[derive(Deserialize)]
struct Subscribe {
    token: String,
}

#[derive(Deserialize)]
struct Watch {
    task_id: Id,
}

#[derive(Deserialize)]
struct Typing {
    task_id: Id,
    typing: bool,
}

fn tenant_room(id: Id) -> String {
    format!("tenant:{id}")
}

fn staff_room(id: Id) -> String {
    format!("staff:{id}")
}

fn task_room(id: Id) -> String {
    format!("task:{id}")
}

impl Realtime {
    pub fn new(db: MySqlPool, verifier: Arc<TokenVerifier>) -> Self {
        let (layer, io) = SocketIo::builder()
            .with_state(Context { db, verifier })
            .build_layer();
        io.ns("/", connect);
        Self { io, layer }
    }

    pub fn layer(&self) -> SocketIoLayer {
        self.layer.clone()
    }

    /// Avisa a todas las personas conectadas de una organización.
    pub async fn tenant(&self, tenant: Id, event: &str, payload: Value) {
        self.emit(tenant_room(tenant), event, payload).await;
    }

    /// Avisa a una persona en todos sus dispositivos.
    pub async fn staff(&self, staff: Id, event: &str, payload: Value) {
        self.emit(staff_room(staff), event, payload).await;
    }

    async fn emit(&self, room: String, event: &str, mut payload: Value) {
        payload["at"] = json!(Utc::now());
        // Un aviso perdido no debe hacer fallar la petición que lo originó.
        if let Err(error) = self.io.to(room).emit(event, &payload).await {
            tracing::warn!(%error, event, "no se pudo emitir el aviso");
        }
    }

    /// Corta las conexiones de una persona para que vuelva a entrar con sus permisos actuales.
    pub async fn disconnect(&self, staff: Id) {
        if let Err(error) = self.io.within(staff_room(staff)).disconnect().await {
            tracing::warn!(%error, "no se pudieron cerrar las conexiones");
        }
    }

    /// Cierra todo; sin esto, el servidor esperaría a que cada cliente se vaya.
    pub async fn close(&self) {
        self.io.close().await;
    }
}

async fn connect(socket: SocketRef) {
    socket.on("subscribe", subscribe);
    socket.on("task_watch", watch);
    socket.on("task_unwatch", unwatch);
    socket.on("task_typing", typing);
    socket.on_disconnect(async |socket: SocketRef, io: SocketIo| {
        for room in socket.rooms() {
            if let Some(task) = room.strip_prefix("task:") {
                announce(&io, &room, task, Some(&socket)).await;
            }
        }
    });
}

fn reply(ack: AckSender, body: Value) {
    if let Err(error) = ack.send(&body) {
        tracing::debug!(%error, "el cliente se fue antes de la respuesta");
    }
}

/// Identifica la conexión y la une a los avisos propios y de sus organizaciones.
async fn subscribe(
    socket: SocketRef,
    State(context): State<Context>,
    TryData(body): TryData<Subscribe>,
    ack: AckSender,
) {
    socket.leave_all();
    socket.extensions.remove::<Session>();
    let joined = async {
        let token = body.map_err(|e| AppError::invalid(e.to_string()))?.token;
        let user = CurrentUser::from(context.verifier.verify(&token).await?);
        let staff = staff::require(&context.db, &user).await?;
        let memberships = staff::active_memberships(&context.db, staff.id).await?;
        let mut rooms = vec![staff_room(staff.id)];
        rooms.extend(memberships.iter().map(|m| tenant_room(m.tenant_id)));
        socket.join(rooms);
        let viewer = Viewer {
            staff_id: staff.id,
            name: staff.full_name,
            avatar_url: staff.avatar_url,
        };
        socket.extensions.insert(Session { user, viewer });
        ApiResult::Ok(json!({ "subscribed": true, "staff_id": staff.id }))
    };
    let body = joined
        .await
        .unwrap_or_else(|error| json!({ "subscribed": false, "detail": error.to_string() }));
    reply(ack, body);
}

async fn can_see(context: &Context, session: &Session, task: Id) -> ApiResult<()> {
    let tenant: Option<Id> = sqlx::query_scalar("SELECT tenant_id FROM tasks WHERE id = ?")
        .bind(task)
        .fetch_optional(&context.db)
        .await?;
    let tenant = TenantContext::resolve(&context.db, &session.user, tenant).await?;
    tasks::find(&context.db, &tenant, task).await?;
    Ok(())
}

/// Anuncia quiénes tienen abierta una tarea, una vez por persona.
async fn announce(io: &SocketIo, room: &str, task: &str, leaving: Option<&SocketRef>) {
    let viewers: BTreeMap<String, Viewer> = io
        .within(room.to_owned())
        .sockets()
        .into_iter()
        .filter(|socket| leaving.is_none_or(|leaving| leaving.id != socket.id))
        .filter_map(|socket| socket.extensions.get::<Session>())
        .map(|session| (session.viewer.staff_id.to_string(), session.viewer))
        .collect();
    let viewers: Vec<Viewer> = viewers.into_values().collect();
    let payload = json!({ "task_id": task, "viewers": viewers });
    let _ = io.to(room.to_owned()).emit("task_presence", &payload).await;
}

async fn watch(
    socket: SocketRef,
    io: SocketIo,
    State(context): State<Context>,
    TryData(body): TryData<Watch>,
    ack: AckSender,
) {
    let session = socket.extensions.get::<Session>();
    let (Some(session), Ok(Watch { task_id })) = (session, body) else {
        return reply(ack, json!({ "watching": false }));
    };
    let watching = can_see(&context, &session, task_id).await.is_ok();
    reply(ack, json!({ "watching": watching }));
    if watching {
        let room = task_room(task_id);
        socket.join(room.clone());
        announce(&io, &room, &task_id.to_string(), None).await;
    }
}

async fn unwatch(socket: SocketRef, io: SocketIo, TryData(body): TryData<Watch>) {
    if let Ok(Watch { task_id }) = body {
        let room = task_room(task_id);
        socket.leave(room.clone());
        announce(&io, &room, &task_id.to_string(), None).await;
    }
}

async fn typing(socket: SocketRef, TryData(body): TryData<Typing>) {
    let (Some(session), Ok(body)) = (socket.extensions.get::<Session>(), body) else {
        return;
    };
    let room = task_room(body.task_id);
    if socket.rooms().iter().any(|joined| *joined == room) {
        let payload = json!({
            "task_id": body.task_id,
            "staff_id": session.viewer.staff_id,
            "name": session.viewer.name,
            "typing": body.typing,
        });
        let _ = socket.to(room).emit("task_typing", &payload).await;
    }
}
