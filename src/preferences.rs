use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, MySqlPool};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    auth::CurrentUser,
    error::{ApiResult, AppError, Problem},
    http::{Body, Data},
    id::Id,
    staff,
    state::AppState,
    text_enum,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(get, update))
}

text_enum! {
    pub enum Locale {
        Es => "es",
        En => "en",
    }
}

text_enum! {
    pub enum Theme {
        System => "system",
        Light => "light",
        Dark => "dark",
    }
}

text_enum! {
    pub enum Sound {
        None => "none",
        Chime => "chime",
        Bubble => "bubble",
        Marimba => "marimba",
        Bell => "bell",
        Pop => "pop",
        Drop => "drop",
        Glass => "glass",
        Success => "success",
        Tick => "tick",
        Classic => "classic",
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(default, deny_unknown_fields)]
pub struct SoundEvents {
    pub commit: Sound,
    pub merge: Sound,
    pub build: Sound,
    pub build_failed: Sound,
    pub task: Sound,
    pub mention: Sound,
}

impl Default for SoundEvents {
    fn default() -> Self {
        Self {
            commit: Sound::Chime,
            merge: Sound::Success,
            build: Sound::Marimba,
            build_failed: Sound::Drop,
            task: Sound::Bubble,
            mention: Sound::Bell,
        }
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Sounds {
    /// Volumen entre 0 y 1.
    #[schema(minimum = 0, maximum = 1)]
    pub volume: f64,
    pub events: SoundEvents,
}

impl Default for Sounds {
    fn default() -> Self {
        Self {
            volume: 0.6,
            events: SoundEvents::default(),
        }
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Preferences {
    pub locale: Locale,
    pub theme: Theme,
    pub sound_enabled: bool,
    pub desktop_alerts: bool,
    pub email_notifications: bool,
    pub sounds: Sounds,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            locale: Locale::Es,
            theme: Theme::System,
            sound_enabled: true,
            desktop_alerts: false,
            email_notifications: true,
            sounds: Sounds::default(),
        }
    }
}

#[derive(FromRow)]
struct Row {
    #[sqlx(try_from = "String")]
    locale: Locale,
    #[sqlx(try_from = "String")]
    theme: Theme,
    sound_enabled: bool,
    desktop_alerts: bool,
    email_notifications: bool,
    sounds: Option<String>,
}

pub async fn load(db: &MySqlPool, staff: Id) -> sqlx::Result<Preferences> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT locale, theme, sound_enabled, desktop_alerts, email_notifications, sounds
         FROM user_preferences WHERE staff_id = ?",
    )
    .bind(staff)
    .fetch_optional(db)
    .await?;
    Ok(row.map_or_else(Preferences::default, |row| Preferences {
        locale: row.locale,
        theme: row.theme,
        sound_enabled: row.sound_enabled,
        desktop_alerts: row.desktop_alerts,
        email_notifications: row.email_notifications,
        // Un ajuste guardado que ya no se entiende vuelve al valor inicial.
        sounds: row
            .sounds
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default(),
    }))
}

/// Aplica `changes` sobre `target`: los objetos se combinan y lo demás se reemplaza.
fn merge(target: &mut Value, changes: Value) {
    match (target, changes) {
        (Value::Object(target), Value::Object(changes)) => {
            for (key, value) in changes {
                merge(target.entry(key).or_insert(Value::Null), value);
            }
        }
        (target, value) => *target = value,
    }
}

fn apply(current: &Preferences, changes: Value) -> ApiResult<Preferences> {
    if !changes.is_object() {
        return Err(AppError::invalid("Envía un objeto con las preferencias."));
    }
    let mut value = serde_json::to_value(current).map_err(|e| AppError::invalid(e.to_string()))?;
    merge(&mut value, changes);
    let next: Preferences =
        serde_json::from_value(value).map_err(|e| AppError::invalid(e.to_string()))?;
    if !(0.0..=1.0).contains(&next.sounds.volume) {
        return Err(AppError::invalid("El volumen debe estar entre 0 y 1."));
    }
    Ok(next)
}

/// Mis preferencias
#[utoipa::path(get, path = "/me/preferences", tag = "me", security(("keycloak" = [])),
    responses((status = 200, body = Data<Preferences>)))]
async fn get(
    State(state): State<AppState>,
    user: CurrentUser,
) -> ApiResult<Json<Data<Preferences>>> {
    let staff = staff::require(&state.db, &user).await?;
    let data = load(&state.db, staff.id).await?;
    Ok(Json(Data { data }))
}

/// Cambia solo las preferencias que se envían, incluso dentro de `sounds`
#[utoipa::path(patch, path = "/me/preferences", tag = "me", security(("keycloak" = [])), request_body = Preferences,
    responses((status = 200, body = Data<Preferences>), (status = 400, body = Problem)))]
async fn update(
    State(state): State<AppState>,
    user: CurrentUser,
    Body(changes): Body<Value>,
) -> ApiResult<Json<Data<Preferences>>> {
    let staff = staff::require(&state.db, &user).await?;
    let data = apply(&load(&state.db, staff.id).await?, changes)?;
    sqlx::query(
        "REPLACE INTO user_preferences
           (staff_id, locale, theme, sound_enabled, desktop_alerts, email_notifications, sounds)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(staff.id)
    .bind(data.locale.as_str())
    .bind(data.theme.as_str())
    .bind(data.sound_enabled)
    .bind(data.desktop_alerts)
    .bind(data.email_notifications)
    .bind(sqlx::types::Json(&data.sounds))
    .execute(&state.db)
    .await?;
    Ok(Json(Data { data }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn changes_only_what_is_sent() {
        let changes = json!({ "theme": "dark", "sounds": { "events": { "task": "none" } } });
        let next = apply(&Preferences::default(), changes).ok().unwrap();
        assert_eq!((next.theme, next.locale), (Theme::Dark, Locale::Es));
        assert_eq!(next.sounds.events.task, Sound::None);
        assert_eq!(next.sounds.events.commit, Sound::Chime);
    }

    #[test]
    fn rejects_unknown_fields_and_values() {
        for changes in [
            json!([]),
            json!({ "otro": 1 }),
            json!({ "locale": "fr" }),
            json!({ "locale": null }),
            json!({ "sounds": { "volume": 1.5 } }),
        ] {
            assert!(
                apply(&Preferences::default(), changes.clone()).is_err(),
                "{changes}"
            );
        }
    }
}
