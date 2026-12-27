use super::Kind;
use crate::{
    mail::{Email, escape},
    preferences::Locale,
};

pub struct Content<'a> {
    pub kind: Kind,
    pub actor: &'a str,
    pub reference: &'a str,
    pub title: &'a str,
    pub detail: Option<&'a str>,
    pub link: &'a str,
}

/// Qué pasó, en una línea.
pub fn headline(locale: Locale, kind: Kind, actor: &str, reference: &str) -> String {
    match (locale, kind) {
        (Locale::Es, Kind::Assigned) => format!("{actor} te asignó {reference}"),
        (Locale::Es, Kind::StatusChanged) => format!("{actor} cambió el estado de {reference}"),
        (Locale::Es, Kind::Comment) => format!("{actor} comentó en {reference}"),
        (Locale::Es, Kind::Mention) => format!("{actor} te mencionó en {reference}"),
        (Locale::Es, Kind::ClosedByCommit) => format!("Un commit de {actor} cerró {reference}"),
        (Locale::Es, Kind::WebMessage) => format!("{actor} escribió desde la web"),
        (Locale::Es, Kind::WebComment) => format!("{actor} comentó en el blog"),
        (Locale::En, Kind::Assigned) => format!("{actor} assigned you {reference}"),
        (Locale::En, Kind::StatusChanged) => format!("{actor} changed the status of {reference}"),
        (Locale::En, Kind::Comment) => format!("{actor} commented on {reference}"),
        (Locale::En, Kind::Mention) => format!("{actor} mentioned you in {reference}"),
        (Locale::En, Kind::ClosedByCommit) => format!("A commit by {actor} closed {reference}"),
        (Locale::En, Kind::WebMessage) => format!("{actor} wrote from the website"),
        (Locale::En, Kind::WebComment) => format!("{actor} commented on the blog"),
    }
}

/// Correo de un aviso. Solo los más importantes se envían por correo.
pub fn build(to: String, locale: Locale, content: &Content) -> Option<Email> {
    if !matches!(
        content.kind,
        Kind::Assigned | Kind::Mention | Kind::ClosedByCommit
    ) {
        return None;
    }
    let headline = headline(locale, content.kind, content.actor, content.reference);
    let (open, footer) = match locale {
        Locale::Es => (
            "Abrir tarea",
            "Recibes este correo porque tienes activados los avisos por correo en WORKER. Puedes desactivarlos en Mi perfil.",
        ),
        Locale::En => (
            "Open task",
            "You get this email because email alerts are on in WORKER. You can turn them off in My profile.",
        ),
    };
    let quote = content.detail.map_or_else(String::new, |detail| {
        format!(
            r#"<blockquote style="margin:0 0 16px;padding:10px 14px;border-left:3px solid #0846a9;background:#f3f6fc;font-size:13px;color:#374151">{}</blockquote>"#,
            escape(detail)
        )
    });
    let html = format!(
        r#"<!doctype html><html><body style="margin:0;background:#f7f7f5;font-family:Segoe UI,Helvetica,Arial,sans-serif;color:#12151f">
<table width="100%" cellpadding="0" cellspacing="0" style="padding:24px 12px"><tr><td align="center">
<table width="560" cellpadding="0" cellspacing="0" style="max-width:560px;background:#ffffff;border:1px solid #e5e7eb;border-radius:10px">
<tr><td style="padding:24px 28px">
<div style="font-size:13px;font-weight:700;color:#0846a9">WORKER</div>
<h1 style="font-size:18px;margin:12px 0 4px">{}</h1>
<p style="margin:0 0 12px;font-size:14px;color:#374151">{}</p>
{quote}
<a href="{}" style="display:inline-block;padding:10px 18px;background:#0846a9;color:#ffffff;text-decoration:none;border-radius:6px;font-size:14px;font-weight:600">{open}</a>
</td></tr>
<tr><td style="padding:14px 28px;border-top:1px solid #e5e7eb;font-size:11px;color:#6b7280">{footer}</td></tr>
</table></td></tr></table></body></html>"#,
        escape(&headline),
        escape(content.title),
        escape(content.link),
    );
    let detail = content
        .detail
        .map_or_else(String::new, |d| format!("\n{d}"));
    let text = format!(
        "{headline}\n{}{detail}\n\n{open}: {}\n\n{footer}",
        content.title, content.link
    );
    let subject = format!("{headline} · {}", content.title);
    Some(Email {
        to,
        subject: subject.chars().take(200).collect(),
        text,
        html,
        ..Email::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content(kind: Kind) -> Content<'static> {
        Content {
            kind,
            actor: "Ana",
            reference: "WEB-1",
            title: "<b>Título</b>",
            detail: Some("mira & responde"),
            link: "https://app.test/t",
        }
    }

    #[test]
    fn writes_in_the_language_of_the_reader_and_escapes_html() {
        let es = build("a@test.dev".into(), Locale::Es, &content(Kind::Mention)).unwrap();
        assert!(es.subject.starts_with("Ana te mencionó en WEB-1"));
        assert!(es.html.contains("&lt;b&gt;Título") && !es.html.contains("<b>"));
        assert!(es.html.contains("mira &amp; responde") && es.text.contains("mira & responde"));
        let en = build("a@test.dev".into(), Locale::En, &content(Kind::Assigned)).unwrap();
        assert!(en.subject.starts_with("Ana assigned you WEB-1"));
    }

    #[test]
    fn minor_notices_send_no_email() {
        assert!(build("a@test.dev".into(), Locale::Es, &content(Kind::Comment)).is_none());
    }
}
