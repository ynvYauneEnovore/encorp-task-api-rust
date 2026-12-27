use std::{error::Error, fmt::Debug, sync::Arc, time::Duration};

use async_imap::{Client, imap_proto::NameAttribute};
use futures_util::TryStreamExt;
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{
        Attachment, Mailbox, MultiPart, SinglePart,
        header::{ContentType, HeaderName, HeaderValue},
    },
    transport::smtp::{
        authentication::Credentials,
        client::{Tls, TlsParameters},
    },
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::{
    TlsConnector,
    rustls::{ClientConfig, RootCertStore, crypto::aws_lc_rs, pki_types::ServerName},
};

use crate::config::{ConfigError, SmtpConfig};

const COPY_TIMEOUT: Duration = Duration::from_secs(30);

type BoxError = Box<dyn Error + Send + Sync>;

#[derive(Default)]
pub struct Email {
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: String,
    /// Remitente distinto del general.
    pub from: Option<Mailbox>,
    /// PNG que el HTML muestra con `cid:logo`.
    pub logo: Option<&'static [u8]>,
    /// Respuesta automática: evita que otra respuesta automática la conteste.
    pub automatic: bool,
    /// Guarda una copia en la carpeta Enviados de la cuenta.
    pub save_copy: bool,
}

/// Envío de correos. Sin `SMTP_HOST` no envía nada.
#[derive(Clone)]
pub struct Mailer(Option<Smtp>);

#[derive(Clone)]
struct Smtp {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
    config: Arc<SmtpConfig>,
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
            config: Arc::new(config.clone()),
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
        let save_copy = email.save_copy;
        let message = match compose(email, &smtp.from) {
            Ok(message) => message,
            Err(error) => {
                tracing::error!(%error, "correo mal formado");
                return false;
            }
        };
        let copy = save_copy.then(|| message.formatted());
        if let Err(error) = smtp.transport.send(message).await {
            tracing::error!(%error, "no se pudo enviar el correo");
            return false;
        }
        if let Some(copy) = copy {
            let config = smtp.config.clone();
            // El correo ya salió: la copia no hace esperar ni cambia el resultado.
            tokio::spawn(async move {
                let result = timeout(COPY_TIMEOUT, copy_to_sent(&config, &copy)).await;
                if let Err(error) = result.map_err(BoxError::from).flatten() {
                    tracing::warn!(%error, "no se guardó la copia en Enviados");
                }
            });
        }
        true
    }
}

fn compose(email: Email, from: &Mailbox) -> Result<Message, BoxError> {
    let html = SinglePart::html(email.html);
    let body = MultiPart::alternative().singlepart(SinglePart::plain(email.text));
    let body = match email.logo {
        Some(logo) => body.multipart(
            MultiPart::related().singlepart(html).singlepart(
                Attachment::new_inline("logo".into())
                    .body(logo.to_vec(), ContentType::parse("image/png")?),
            ),
        ),
        None => body.singlepart(html),
    };
    let mut message = Message::builder()
        .from(email.from.unwrap_or_else(|| from.clone()))
        .to(email.to.parse()?)
        .subject(email.subject)
        .multipart(body)?;
    if email.automatic {
        for (name, value) in [
            ("Auto-Submitted", "auto-replied"),
            ("X-Auto-Response-Suppress", "All"),
        ] {
            let name = HeaderName::new_from_ascii_str(name);
            let header = HeaderValue::new(name, value.into());
            message.headers_mut().insert_raw(header);
        }
    }
    Ok(message)
}

async fn copy_to_sent(config: &SmtpConfig, message: &[u8]) -> Result<(), BoxError> {
    let Some((user, password)) = &config.credentials else {
        return Ok(());
    };
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let tls = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let stream = TcpStream::connect((config.host.as_str(), config.imap_port)).await?;
    let host = ServerName::try_from(config.host.clone())?;
    let stream = TlsConnector::from(Arc::new(tls))
        .connect(host, stream)
        .await?;
    append_to_sent(stream, user, password, message).await
}

/// Guarda el mensaje, ya leído, en la carpeta que el servidor señala como Enviados.
async fn append_to_sent<S>(
    stream: S,
    user: &str,
    password: &str,
    message: &[u8],
) -> Result<(), BoxError>
where
    S: AsyncRead + AsyncWrite + Unpin + Debug + Send,
{
    let mut client = Client::new(stream);
    client
        .read_response()
        .await?
        .ok_or("el servidor cerró la conexión")?;
    let mut session = client
        .login(user, password)
        .await
        .map_err(|(error, _)| error)?;
    let folders: Vec<_> = session
        .list(Some(""), Some("*"))
        .await?
        .try_collect()
        .await?;
    let sent = folders
        .iter()
        .find(|folder| folder.attributes().contains(&NameAttribute::Sent))
        .ok_or("la cuenta no tiene carpeta Enviados")?;
    session
        .append(sent.name(), Some("(\\Seen)"), None, message)
        .await?;
    session.logout().await?;
    Ok(())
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

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, duplex, split};

    use super::*;

    #[tokio::test]
    async fn saves_the_copy_in_the_sent_folder() {
        let (client, server) = duplex(4096);
        let server = tokio::spawn(async move {
            let (reader, mut writer) = split(server);
            let mut reader = BufReader::new(reader);
            writer.write_all(b"* OK listo\r\n").await.unwrap();
            let mut saved = (String::new(), Vec::new());
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let (tag, command) = line.trim_end().split_once(' ').unwrap();
                if command.starts_with("LIST") {
                    let folders = b"* LIST (\\HasNoChildren) \".\" INBOX\r\n* LIST (\\HasNoChildren \\Sent) \".\" \"INBOX.Enviados\"\r\n";
                    writer.write_all(folders).await.unwrap();
                }
                if let Some(append) = command.strip_prefix("APPEND ") {
                    let (_, size) = append.rsplit_once('{').unwrap();
                    writer.write_all(b"+ adelante\r\n").await.unwrap();
                    let size: usize = size.trim_end_matches('}').parse().unwrap();
                    saved = (append.to_owned(), vec![0; size]);
                    reader.read_exact(&mut saved.1).await.unwrap();
                    reader.read_line(&mut String::new()).await.unwrap();
                }
                let done = format!("{tag} OK\r\n");
                writer.write_all(done.as_bytes()).await.unwrap();
                if command == "LOGOUT" {
                    return saved;
                }
            }
        });
        append_to_sent(client, "ana", "cla\"ve", b"Subject: hola\r\n\r\nhola")
            .await
            .unwrap();
        let (command, message) = server.await.unwrap();
        assert!(
            command.starts_with("\"INBOX.Enviados\" (\\Seen) {"),
            "{command}"
        );
        assert_eq!(message, b"Subject: hola\r\n\r\nhola");
    }
}
