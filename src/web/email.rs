//! Correos a quienes escriben desde el sitio, en su idioma.

use lettre::message::Mailbox;

use super::WebLocale;
use crate::{
    config::BrandConfig,
    id::Id,
    mail::{Email, escape},
};

struct Copy {
    subject: &'static str,
    hello: &'static str,
    hello_plain: &'static str,
    title: &'static str,
    lead: &'static str,
    body: &'static str,
    reference: &'static str,
    service: &'static str,
    next_title: &'static str,
    steps: [&'static str; 3],
    more: &'static str,
    whatsapp: &'static str,
    bye: &'static str,
    team: &'static str,
    why: &'static str,
    original: &'static str,
}

const ES: Copy = Copy {
    subject: "Recibimos su solicitud | {brand}",
    hello: "Estimado/a",
    hello_plain: "Estimado cliente",
    title: "Gracias por confiar en {brand}",
    lead: "Su solicitud fue recibida y ya está en manos de nuestro equipo.",
    body: "Agradecemos su interés en nuestros servicios. Un especialista revisará su solicitud y se comunicará con usted en breve.",
    reference: "N.º de solicitud",
    service: "Servicio de interés",
    next_title: "Próximos pasos",
    steps: [
        "Analizamos su solicitud y lo que su empresa necesita.",
        "Nos comunicamos con usted para conocer los detalles.",
        "Le presentamos una propuesta con alcance, etapas y tiempos.",
    ],
    more: "¿Desea agregar información? Responda a este correo.",
    whatsapp: "Escribir por WhatsApp",
    bye: "Atentamente,",
    team: "Equipo de Soporte",
    why: "Recibe este correo porque se usó esta dirección en el formulario de nuestro sitio. Si no fue usted, puede ignorarlo.",
    original: "Su mensaje",
};

const EN: Copy = Copy {
    subject: "We received your request | {brand}",
    hello: "Dear",
    hello_plain: "Dear customer",
    title: "Thank you for trusting {brand}",
    lead: "Your request has been received and is now with our team.",
    body: "We appreciate your interest in our services. A specialist will review your request and contact you shortly.",
    reference: "Request no.",
    service: "Service of interest",
    next_title: "Next steps",
    steps: [
        "We review your request and what your company needs.",
        "We contact you to go over the details.",
        "We present a proposal with scope, stages and timeline.",
    ],
    more: "Would you like to add information? Reply to this email.",
    whatsapp: "Message us on WhatsApp",
    bye: "Sincerely,",
    team: "Support Team",
    why: "You are receiving this email because this address was used in the form on our website. If it was not you, you can ignore it.",
    original: "Your message",
};

const PT: Copy = Copy {
    subject: "Recebemos a sua solicitação | {brand}",
    hello: "Prezado(a)",
    hello_plain: "Prezado cliente",
    title: "Obrigado por confiar em {brand}",
    lead: "A sua solicitação foi recebida e já está com a nossa equipe.",
    body: "Agradecemos o seu interesse em nossos serviços. Um especialista analisará a sua solicitação e entrará em contato em breve.",
    reference: "N.º da solicitação",
    service: "Serviço de interesse",
    next_title: "Próximos passos",
    steps: [
        "Analisamos a sua solicitação e o que a sua empresa precisa.",
        "Entramos em contato para conhecer os detalhes.",
        "Apresentamos uma proposta com escopo, etapas e prazos.",
    ],
    more: "Deseja acrescentar informações? Responda a este e-mail.",
    whatsapp: "Escrever no WhatsApp",
    bye: "Atenciosamente,",
    team: "Equipe de Suporte",
    why: "Você recebeu este e-mail porque este endereço foi usado no formulário do nosso site. Se não foi você, pode ignorá-lo.",
    original: "Sua mensagem",
};

const FR: Copy = Copy {
    subject: "Nous avons reçu votre demande | {brand}",
    hello: "Bonjour",
    hello_plain: "Bonjour",
    title: "Merci de votre confiance",
    lead: "Votre demande a bien été reçue et transmise à notre équipe.",
    body: "Nous vous remercions de l’intérêt porté à nos services. Un spécialiste étudiera votre demande et vous contactera prochainement.",
    reference: "N° de demande",
    service: "Service souhaité",
    next_title: "Prochaines étapes",
    steps: [
        "Nous étudions votre demande et les besoins de votre entreprise.",
        "Nous vous contactons pour préciser les détails.",
        "Nous vous présentons une proposition avec périmètre, étapes et délais.",
    ],
    more: "Vous souhaitez ajouter une information ? Répondez à cet e-mail.",
    whatsapp: "Écrire sur WhatsApp",
    bye: "Cordialement,",
    team: "Équipe Support",
    why: "Vous recevez cet e-mail car cette adresse a été utilisée dans le formulaire de notre site. Si ce n’était pas vous, ignorez-le.",
    original: "Votre message",
};

const DE: Copy = Copy {
    subject: "Wir haben Ihre Anfrage erhalten | {brand}",
    hello: "Guten Tag",
    hello_plain: "Guten Tag",
    title: "Vielen Dank für Ihr Vertrauen",
    lead: "Ihre Anfrage ist eingegangen und liegt unserem Team vor.",
    body: "Vielen Dank für Ihr Interesse an unseren Leistungen. Ein Spezialist prüft Ihre Anfrage und meldet sich in Kürze bei Ihnen.",
    reference: "Anfrage-Nr.",
    service: "Gewünschte Leistung",
    next_title: "Nächste Schritte",
    steps: [
        "Wir prüfen Ihre Anfrage und den Bedarf Ihres Unternehmens.",
        "Wir kontaktieren Sie, um die Details zu klären.",
        "Wir legen Ihnen ein Angebot mit Umfang, Etappen und Zeitplan vor.",
    ],
    more: "Möchten Sie etwas ergänzen? Antworten Sie auf diese E-Mail.",
    whatsapp: "Per WhatsApp schreiben",
    bye: "Mit freundlichen Grüßen",
    team: "Support-Team",
    why: "Sie erhalten diese E-Mail, weil diese Adresse im Formular auf unserer Website verwendet wurde. Falls Sie das nicht waren, ignorieren Sie sie bitte.",
    original: "Ihre Nachricht",
};

fn copy(locale: WebLocale) -> &'static Copy {
    match locale {
        WebLocale::Es => &ES,
        WebLocale::En => &EN,
        WebLocale::Pt => &PT,
        WebLocale::Fr => &FR,
        WebLocale::De => &DE,
    }
}

/// Partes de la plantilla común. Todas llegan ya escapadas.
struct Layout<'a> {
    locale: WebLocale,
    brand: &'a BrandConfig,
    subject: &'a str,
    title: &'a str,
    lead: Option<&'a str>,
    note: Option<&'a str>,
    /// Filas `<tr>` del cuerpo.
    rows: String,
}

/// Marca al pie del correo: nombre, contacto y sitio, los que estén configurados.
fn signature(brand: &BrandConfig) -> String {
    let mut html = format!(
        r#"<strong style="color:#001a4d;">{}</strong>"#,
        escape(&brand.name)
    );
    if let Some(contact) = &brand.contact {
        html += &format!("<br>{}", escape(contact));
    }
    if let Some(url) = &brand.url {
        let label = url.split_once("://").map_or(url.as_str(), |(_, rest)| rest);
        html += &format!(
            r#"<br><a href="{}" style="color:#003399;">{}</a>"#,
            escape(url),
            escape(label)
        );
    }
    html
}

/// Firma del texto sin formato.
fn plain_signature(copy: &Copy, brand: &BrandConfig) -> String {
    let url = brand
        .url
        .as_ref()
        .map_or_else(String::new, |url| format!("\n{url}"));
    format!("{}\n{}\n{}{url}", copy.bye, copy.team, brand.name)
}

fn render(layout: &Layout) -> String {
    let lead = layout.lead.map_or_else(String::new, |lead| {
        format!(r#"<p style="margin:14px 0 0 0;font-size:17px;line-height:26px;color:#c9d6f2;">{lead}</p>"#)
    });
    let note = layout.note.map_or_else(String::new, |note| {
        format!(r#"<br><br><span style="font-size:12px;line-height:18px;">{note}</span>"#)
    });
    format!(
        r##"<!DOCTYPE html>
<html lang="{lang}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{subject}</title></head>
<body style="margin:0;padding:0;background-color:#e9edf5;">
<table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0" bgcolor="#e9edf5"><tr><td align="center" style="padding:32px 12px;">
<table role="presentation" width="620" cellpadding="0" cellspacing="0" border="0" bgcolor="#ffffff" style="width:100%;max-width:620px;background-color:#ffffff;font-family:Inter,'Segoe UI',Helvetica,Arial,sans-serif;color:#0a0f1c;">
<tr><td bgcolor="#001a4d" style="background-color:#001a4d;padding:30px 40px 0 40px;"><p style="margin:0;font-size:20px;line-height:26px;font-weight:700;color:#ffffff;">{brand}</p></td></tr>
<tr><td bgcolor="#001a4d" style="background-color:#001a4d;padding:32px 40px 36px 40px;"><p style="margin:0;font-size:28px;line-height:36px;font-weight:700;color:#ffffff;">{title}</p>{lead}</td></tr>
{rows}
<tr><td bgcolor="#f3f6fc" style="background-color:#f3f6fc;padding:26px 40px 28px 40px;font-size:13px;line-height:21px;color:#56607a;">{signature}{note}</td></tr>
</table></td></tr></table></body></html>"##,
        lang = layout.locale.as_str(),
        subject = layout.subject,
        title = layout.title,
        rows = layout.rows,
        brand = escape(&layout.brand.name),
        signature = signature(layout.brand),
    )
}

/// Texto recibido que se puede repetir en un correo automático: solo lo que parece un nombre.
/// Así nadie usa el formulario para enviar enlaces a otras personas.
fn safe_label(value: &str) -> Option<String> {
    let clean = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let named = clean.starts_with(char::is_alphabetic)
        && clean
            .chars()
            .all(|c| c.is_alphabetic() || " '’-".contains(c));
    (named && clean.chars().count() <= 60).then_some(clean)
}

/// Agradecimiento automático a quien escribió desde el sitio.
pub fn thanks(
    (from, brand): (Mailbox, &BrandConfig),
    to: String,
    locale: WebLocale,
    id: Id,
    name: &str,
    service: Option<&str>,
) -> Email {
    let copy = copy(locale);
    let hello = match safe_label(name) {
        Some(name) => format!("{} {name}", copy.hello),
        None => copy.hello_plain.to_owned(),
    };
    // Los primeros caracteres de estos identificadores son la fecha: los últimos sí distinguen.
    let id = id.to_string();
    let mut details = vec![(copy.reference, id[id.len() - 8..].to_uppercase())];
    details.extend(service.and_then(safe_label).map(|s| (copy.service, s)));

    let mut text = format!("{hello}:\n\n{}\n{}\n\n", copy.lead, copy.body);
    let mut detail_rows = String::new();
    for (label, value) in &details {
        text += &format!("{label}: {value}\n");
        detail_rows += &format!(
            r#"<tr><td style="padding:14px 0;font-size:14px;color:#56607a;">{label}</td><td align="right" style="padding:14px 0 14px 16px;font-size:15px;font-weight:700;color:#0a0f1c;">{}</td></tr>"#,
            escape(value)
        );
    }
    text += &format!("\n{}\n", copy.next_title);
    let mut step_rows = String::new();
    for (number, step) in (1..).zip(copy.steps) {
        text += &format!("{number}. {step}\n");
        step_rows += &format!(
            r##"<tr><td width="44" valign="top" style="padding:3px 0 18px 0;font-size:15px;line-height:24px;font-weight:700;color:#003399;">{number}.</td><td valign="top" style="padding:3px 0 18px 0;font-size:15px;line-height:24px;color:#0a0f1c;">{step}</td></tr>"##
        );
    }
    text += &format!("\n{}\n", copy.more);
    let mut button = String::new();
    if let Some(link) = &brand.whatsapp {
        text += &format!("WhatsApp: {link}\n");
        button = format!(
            r##"<table role="presentation" cellpadding="0" cellspacing="0" border="0"><tr><td bgcolor="#003399" style="background-color:#003399;border-radius:6px;"><a href="{}" style="display:inline-block;padding:15px 30px;font-size:16px;font-weight:700;color:#ffffff;text-decoration:none;">{}</a></td></tr></table>"##,
            escape(link),
            copy.whatsapp
        );
    }
    text += &format!("\n{}\n\n{}", plain_signature(copy, brand), copy.why);
    let subject = copy.subject.replace("{brand}", &brand.name);
    let title = escape(&copy.title.replace("{brand}", &brand.name));
    let rows = format!(
        r##"<tr><td style="padding:38px 40px 0 40px;font-size:16px;line-height:26px;"><p style="margin:0 0 14px 0;font-weight:700;">{hello}:</p><p style="margin:0;">{body}</p></td></tr>
<tr><td style="padding:26px 40px 0 40px;"><table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0" style="border-top:2px solid #003399;border-bottom:1px solid #dfe4ee;">{detail_rows}</table></td></tr>
<tr><td style="padding:34px 40px 0 40px;"><p style="margin:0 0 20px 0;font-size:19px;line-height:26px;font-weight:700;color:#001a4d;">{next}</p><table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0">{step_rows}</table></td></tr>
<tr><td style="padding:12px 40px 0 40px;"><p style="margin:0 0 18px 0;font-size:15px;line-height:24px;">{more}</p>{button}</td></tr>
<tr><td style="padding:34px 40px 40px 40px;font-size:15px;line-height:24px;">{bye}<br><strong>{team}</strong><br>{brand}</td></tr>"##,
        hello = escape(&hello),
        body = copy.body,
        next = copy.next_title,
        more = copy.more,
        bye = copy.bye,
        team = copy.team,
        brand = escape(&brand.name),
    );
    let html = render(&Layout {
        locale,
        brand,
        subject: &escape(&subject),
        title: &title,
        lead: Some(copy.lead),
        note: Some(copy.why),
        rows,
    });
    Email {
        to,
        subject,
        text,
        html,
        from: Some(from),
        automatic: true,
        save_copy: true,
    }
}

/// Respuesta escrita por el equipo, con el mensaje original al pie.
pub fn reply(
    (from, brand): (Mailbox, &BrandConfig),
    to: String,
    locale: WebLocale,
    name: &str,
    (subject, content): (String, &str),
    original: Option<&str>,
) -> Email {
    let copy = copy(locale);
    let hello = format!("{} {name}:", copy.hello);
    let lines = |value: &str| escape(value).replace("\r\n", "<br>").replace('\n', "<br>");
    let mut text = format!("{hello}\n\n{content}\n\n{}", plain_signature(copy, brand));
    let mut rows = format!(
        r#"<tr><td style="padding:36px 40px 0 40px;font-size:16px;line-height:26px;"><p style="margin:0 0 14px 0;font-weight:700;">{}</p><p style="margin:0;">{}</p></td></tr>
<tr><td style="padding:30px 40px 34px 40px;font-size:15px;line-height:24px;">{}<br><strong>{}</strong><br>{}</td></tr>"#,
        escape(&hello),
        lines(content),
        copy.bye,
        copy.team,
        escape(&brand.name)
    );
    if let Some(original) = original {
        text += &format!("\n\n{}:\n{original}", copy.original);
        rows += &format!(
            r#"<tr><td style="padding:0 40px 36px 40px;"><p style="margin:0;padding:18px 0 0 0;border-top:1px solid #dfe4ee;font-size:13px;line-height:21px;color:#56607a;"><strong>{}</strong><br>{}</p></td></tr>"#,
            copy.original,
            lines(original)
        );
    }
    let title = escape(&subject);
    let html = render(&Layout {
        locale,
        brand,
        subject: &title,
        title: &title,
        lead: None,
        note: None,
        rows,
    });
    Email {
        to,
        subject,
        text,
        html,
        from: Some(from),
        automatic: false,
        save_copy: true,
    }
}

/// Aviso al buzón del equipo con lo que llegó desde el sitio.
pub fn notice(to: String, title: &str, details: &[(&str, Option<&str>)], link: &str) -> Email {
    let mut text = format!("{title}\n\n");
    let mut rows = String::new();
    for (label, value) in details {
        let Some(value) = value else { continue };
        text += &format!("{label}: {value}\n");
        rows += &format!(
            r#"<tr><td style="padding:4px 12px 4px 0;color:#64748b;vertical-align:top">{label}</td><td style="padding:4px 0;white-space:pre-wrap">{}</td></tr>"#,
            escape(value)
        );
    }
    text += &format!("\n{link}");
    let html = format!(
        r#"<div style="font-family:system-ui,sans-serif;font-size:14px;color:#0f172a"><h2 style="font-size:16px;margin:0 0 12px">{}</h2><table style="border-collapse:collapse">{rows}</table><p style="margin-top:16px"><a href="{}" style="color:#2563eb">Abrir en WORKER</a></p></div>"#,
        escape(title),
        escape(link)
    );
    Email {
        to,
        subject: title.chars().take(180).collect(),
        text,
        html,
        ..Email::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from() -> Mailbox {
        "Equipo <hola@example.com>".parse().unwrap()
    }

    fn brand() -> BrandConfig {
        BrandConfig {
            name: "Luz & Co".into(),
            url: Some("https://luz.test".into()),
            whatsapp: Some("https://wa.me/59170000000".into()),
            contact: Some("Calle 1, La Paz".into()),
        }
    }

    #[test]
    fn shows_only_the_configured_brand() {
        let build = |brand: &BrandConfig| {
            let to = "a@b.c".into();
            thanks((from(), brand), to, WebLocale::Es, Id::new(), "Ana", None)
        };
        let full = build(&brand());
        assert_eq!(full.subject, "Recibimos su solicitud | Luz & Co");
        assert!(full.html.contains("Gracias por confiar en Luz &amp; Co"));
        for shown in ["https://luz.test", "wa.me/59170000000"] {
            assert!(
                full.html.contains(shown) && full.text.contains(shown),
                "{shown}"
            );
        }
        assert!(full.html.contains("Calle 1, La Paz"));
        let bare = build(&BrandConfig {
            name: "Luz".into(),
            url: None,
            whatsapp: None,
            contact: None,
        });
        assert!(!bare.html.contains("href=") && !bare.text.contains("WhatsApp"));
        assert!(!bare.html.contains("{brand}") && !bare.subject.contains('{'));
    }

    #[test]
    fn automatic_mail_never_repeats_links() {
        let service = Some("gratis.example.com");
        let build = |name| {
            thanks(
                (from(), &brand()),
                "a@b.c".into(),
                WebLocale::En,
                Id::new(),
                name,
                service,
            )
        };
        let mail = build("Visit http://malo.test");
        assert!(mail.html.contains("Dear customer:"));
        assert!(!mail.text.contains("malo.test") && !mail.text.contains("gratis"));
        assert!(
            build("  Zoë   O'Brien ")
                .text
                .starts_with("Dear Zoë O'Brien:")
        );
        assert!(mail.automatic);
    }

    #[test]
    fn replies_escape_what_people_write() {
        let content = ("Re <b>".to_owned(), "uno\ndos <script>");
        let mail = reply(
            (from(), &brand()),
            "a@b.c".into(),
            WebLocale::Es,
            "Ana & Co",
            content,
            Some("<i>hola</i>"),
        );
        assert!(mail.html.contains("uno<br>dos &lt;script&gt;"));
        assert!(mail.html.contains("Ana &amp; Co") && mail.html.contains("&lt;i&gt;hola"));
        assert_eq!(mail.subject, "Re <b>");
    }
}
