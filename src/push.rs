//! Avisos a teléfonos mediante el servicio de Expo.

use std::{sync::Arc, time::Duration};

use axum::{extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{MySql, MySqlPool, QueryBuilder, types::Json as JsonText};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    auth::CurrentUser,
    config::{ConfigError, PushConfig},
    error::{ApiResult, AppError, Problem},
    http::Body,
    id::Id,
    staff,
    state::AppState,
    text_enum,
};

/// Máximo de mensajes que Expo acepta por petición.
const BATCH: usize = 100;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(link))
        .routes(routes!(unlink))
}

text_enum! {
    pub enum PushEvent {
        TaskTeam => "task_team",
        TaskMine => "task_mine",
        Commit => "commit",
        Build => "build",
        BuildFailed => "build_failed",
    }
}

text_enum! {
    pub enum PushSound {
        Cristal => "cristal",
        Gota => "gota",
        Brisa => "brisa",
        Pulso => "pulso",
        Marimba => "marimba",
        Aurora => "aurora",
        Campana => "campana",
        Toque => "toque",
        Alerta => "alerta",
        None => "none",
    }
}

text_enum! {
    pub enum Platform {
        Ios => "ios",
        Android => "android",
    }
}

/// Sonido de cada tipo de aviso en un teléfono; sin elegir, el del sistema.
#[derive(Default, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct PushSounds {
    pub task_team: Option<PushSound>,
    pub task_mine: Option<PushSound>,
    pub commit: Option<PushSound>,
    pub build: Option<PushSound>,
    pub build_failed: Option<PushSound>,
}

impl PushSounds {
    /// Canal de Android y archivo de sonido, con los nombres que ya usa la app.
    fn channel(&self, event: PushEvent) -> (String, Option<String>) {
        let sound = match event {
            PushEvent::TaskTeam => self.task_team,
            PushEvent::TaskMine => self.task_mine,
            PushEvent::Commit => self.commit,
            PushEvent::Build => self.build,
            PushEvent::BuildFailed => self.build_failed,
        };
        match sound {
            None => ("actividad".into(), Some("default".into())),
            Some(sound) => {
                let file = (sound != PushSound::None).then(|| format!("{}.wav", sound.as_str()));
                (format!("w_{}_{}", event.as_str(), sound.as_str()), file)
            }
        }
    }
}

#[derive(Deserialize, ToSchema)]
pub struct Device {
    #[schema(example = "ExponentPushToken[xxxxxxxxxxxxxxxxxxxxxx]")]
    token: String,
    platform: Option<Platform>,
    /// Si no se envía, se conservan los sonidos ya elegidos.
    sounds: Option<PushSounds>,
}

#[derive(Deserialize, ToSchema)]
pub struct DeviceToken {
    token: String,
}

fn valid(token: &str) -> bool {
    ["ExponentPushToken[", "ExpoPushToken["]
        .iter()
        .find_map(|prefix| token.strip_prefix(prefix)?.strip_suffix(']'))
        .is_some_and(|id| {
            (10..=200).contains(&id.len())
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c))
        })
}

pub struct Message {
    pub event: PushEvent,
    pub title: String,
    pub body: String,
    /// Lo que la app usa para abrir la pantalla correcta.
    pub data: Value,
}

#[derive(Deserialize)]
struct Tickets {
    #[serde(default)]
    data: Vec<Value>,
}

#[derive(Clone)]
pub struct Push {
    http: reqwest::Client,
    config: Arc<PushConfig>,
}

impl Push {
    pub fn new(config: PushConfig) -> Result<Self, ConfigError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| ConfigError::Invalid("EXPO_PUSH_URL"))?;
        Ok(Self {
            http,
            config: Arc::new(config),
        })
    }

    /// Envía sin hacer esperar a la petición. Si falla, solo queda en los registros.
    pub fn send(&self, db: &MySqlPool, staff: Vec<Id>, message: Message) {
        if staff.is_empty() {
            return;
        }
        let (push, db) = (self.clone(), db.clone());
        tokio::spawn(async move {
            if let Err(error) = push.deliver(&db, &staff, &message).await {
                tracing::warn!(error, "no se pudo enviar el aviso al teléfono");
            }
        });
    }

    async fn deliver(&self, db: &MySqlPool, staff: &[Id], message: &Message) -> Result<(), String> {
        let mut query = QueryBuilder::<MySql>::new(
            "SELECT token, sounds FROM mobile_push_devices WHERE staff_id IN (",
        );
        let mut ids = query.separated(", ");
        for id in staff {
            ids.push_bind(*id);
        }
        query.push(")");
        let devices: Vec<(String, Option<String>)> = query
            .build_query_as()
            .fetch_all(db)
            .await
            .map_err(|e| e.to_string())?;
        for batch in devices.chunks(BATCH) {
            let messages: Vec<Value> = batch
                .iter()
                .map(|(token, sounds)| {
                    let sounds: PushSounds = sounds
                        .as_deref()
                        .and_then(|json| serde_json::from_str(json).ok())
                        .unwrap_or_default();
                    let (channel, sound) = sounds.channel(message.event);
                    json!({
                        "to": token, "title": message.title, "body": message.body, "data": message.data,
                        "sound": sound, "channelId": channel, "priority": "high",
                    })
                })
                .collect();
            let tickets = self
                .post(&messages)
                .await
                .map_err(|e| e.without_url().to_string())?;
            for ((token, _), ticket) in batch.iter().zip(tickets.data) {
                // La app se desinstaló: ese teléfono ya no existe para Expo.
                if ticket["details"]["error"] == "DeviceNotRegistered" {
                    sqlx::query("DELETE FROM mobile_push_devices WHERE token = ?")
                        .bind(token)
                        .execute(db)
                        .await
                        .map_err(|e| e.to_string())?;
                }
            }
        }
        Ok(())
    }

    async fn post(&self, messages: &[Value]) -> reqwest::Result<Tickets> {
        let mut request = self.http.post(&self.config.url).json(messages);
        if let Some(token) = &self.config.token {
            request = request.bearer_auth(token);
        }
        request.send().await?.error_for_status()?.json().await
    }
}

/// Vincula este teléfono conmigo; si era de otra persona, deja de recibir sus avisos
#[utoipa::path(put, path = "/me/devices", tag = "móvil", security(("keycloak" = [])), request_body = Device,
    responses((status = 204), (status = 400, body = Problem)))]
async fn link(
    State(state): State<AppState>,
    user: CurrentUser,
    Body(body): Body<Device>,
) -> ApiResult<StatusCode> {
    let staff = staff::require(&state.db, &user).await?;
    if !valid(&body.token) {
        return Err(AppError::invalid(
            "El identificador del teléfono no es válido.",
        ));
    }
    sqlx::query(
        "INSERT INTO mobile_push_devices (id, token, platform, staff_id, sounds) VALUES (?, ?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE platform = VALUES(platform), staff_id = VALUES(staff_id),
           sounds = COALESCE(VALUES(sounds), sounds), last_seen_at = NOW()",
    )
    .bind(Id::new())
    .bind(&body.token)
    .bind(body.platform.map(|platform| platform.as_str()))
    .bind(staff.id)
    .bind(body.sounds.map(JsonText))
    .execute(&state.db)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Deja de enviar mis avisos a este teléfono, por ejemplo al cerrar sesión
#[utoipa::path(post, path = "/me/devices/unlink", tag = "móvil", security(("keycloak" = [])), request_body = DeviceToken,
    responses((status = 204)))]
async fn unlink(
    State(state): State<AppState>,
    user: CurrentUser,
    Body(body): Body<DeviceToken>,
) -> ApiResult<StatusCode> {
    let staff = staff::require(&state.db, &user).await?;
    sqlx::query("DELETE FROM mobile_push_devices WHERE token = ? AND staff_id = ?")
        .bind(&body.token)
        .bind(staff.id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_expo_tokens() {
        assert!(valid("ExponentPushToken[abcDEF_-123]"));
        for bad in [
            "",
            "ExponentPushToken[]",
            "ExponentPushToken[abcdefghij",
            "Otro[abcdefghij]",
            "ExpoPushToken[abc def ghij]",
        ] {
            assert!(!valid(bad), "{bad}");
        }
    }

    #[test]
    fn picks_the_channel_and_sound() {
        let sounds = PushSounds {
            commit: Some(PushSound::Gota),
            build: Some(PushSound::None),
            ..Default::default()
        };
        assert_eq!(
            sounds.channel(PushEvent::Commit),
            ("w_commit_gota".into(), Some("gota.wav".into()))
        );
        assert_eq!(
            sounds.channel(PushEvent::Build),
            ("w_build_none".into(), None)
        );
        assert_eq!(
            sounds.channel(PushEvent::TaskMine),
            ("actividad".into(), Some("default".into()))
        );
    }
}
