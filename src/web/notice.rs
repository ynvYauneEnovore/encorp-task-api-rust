//! Avisos al equipo cuando llega algo desde el sitio.

use super::email;
use crate::{
    access::Permission,
    id::Id,
    notifications::{self, Kind},
    state::AppState,
};

pub struct Arrival {
    pub kind: Kind,
    /// Quién escribió.
    pub from: String,
    pub title: String,
    /// Ruta del panel, con su consulta.
    pub link: String,
    pub details: Vec<(&'static str, Option<String>)>,
}

/// Avisa en el panel y por correo sin hacer esperar a quien escribió.
pub fn announce(state: &AppState, tenant: Id, arrival: Arrival) {
    let state = state.clone();
    tokio::spawn(async move {
        let permission = match arrival.kind {
            Kind::WebComment => Permission::WebModerate,
            _ => Permission::WebRead,
        };
        notifications::notify_web(&state, tenant, permission, &arrival).await;
        let Some(to) = state.web.notify_email.as_deref() else {
            return;
        };
        let details: Vec<_> = arrival
            .details
            .iter()
            .map(|(label, value)| (*label, value.as_deref()))
            .collect();
        let link = format!("{}{}&tenant={tenant}", state.app_url, arrival.link);
        let title = format!("{} · {}", arrival.title, arrival.from);
        let notice = email::notice(to.to_owned(), &title, &details, &link);
        state.mailer.send(notice).await;
    });
}
