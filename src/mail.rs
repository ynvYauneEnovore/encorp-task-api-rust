use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{Mailbox, MultiPart},
    transport::smtp::{
        authentication::Credentials,
        client::{Tls, TlsParameters},
    },
};

use crate::config::{ConfigError, SmtpConfig};

pub struct Email {
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: String,
}

/// Envío de correos. Sin `SMTP_HOST` no envía nada.
#[derive(Clone)]
pub struct Mailer(Option<Smtp>);

#[derive(Clone)]
struct Smtp {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
}

impl Mailer {
    pub fn new(config: Option<&SmtpConfig>) -> Result<Self, ConfigError> {
        let Some(config) = config else {
            return Ok(Self(None));
        };
        let from = config
            .from
            .parse()
            .map_err(|_| ConfigError::Invalid("SMTP_FROM"))?;
        let tls = TlsParameters::new(config.host.clone())
            .map_err(|_| ConfigError::Invalid("SMTP_HOST"))?;
        let mut transport =
            AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&config.host).port(config.port);
        if let Some((user, password)) = &config.credentials {
            transport = transport.credentials(Credentials::new(user.clone(), password.clone()));
        }
        transport = transport.tls(match (config.secure, &config.credentials) {
            (true, _) => Tls::Wrapper(tls),
            // La contraseña nunca viaja sin cifrar.
            (false, Some(_)) => Tls::Required(tls),
            (false, None) => Tls::Opportunistic(tls),
        });
        Ok(Self(Some(Smtp {
            transport: transport.build(),
            from,
        })))
    }

    pub fn enabled(&self) -> bool {
        self.0.is_some()
    }

    /// Envía un correo; el fallo queda en el registro sin la dirección del destinatario.
    pub async fn send(&self, email: Email) -> bool {
        let Some(smtp) = &self.0 else {
            return false;
        };
        let Ok(to) = email.to.parse() else {
            tracing::warn!("correo no enviado: la dirección no es válida");
            return false;
        };
        let message = Message::builder()
            .from(smtp.from.clone())
            .to(to)
            .subject(email.subject)
            .multipart(MultiPart::alternative_plain_html(email.text, email.html));
        let message = match message {
            Ok(message) => message,
            Err(error) => {
                tracing::error!(%error, "correo mal formado");
                return false;
            }
        };
        match smtp.transport.send(message).await {
            Ok(_) => true,
            Err(error) => {
                tracing::error!(%error, "no se pudo enviar el correo");
                false
            }
        }
    }
}

/// Texto seguro dentro de HTML.
pub fn escape(text: &str) -> String {
    let mut safe = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => safe.push_str("&amp;"),
            '<' => safe.push_str("&lt;"),
            '>' => safe.push_str("&gt;"),
            '"' => safe.push_str("&quot;"),
            '\'' => safe.push_str("&#39;"),
            c => safe.push(c),
        }
    }
    safe
}
