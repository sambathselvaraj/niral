//! Sending finished reports by email.

use lettre::address::Envelope;
use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Certificate, Tls, TlsParameters};
use lettre::transport::smtp::extension::ClientId;
use lettre::{Address, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::time::Duration;

const ATTEMPTS: u32 = 3;
const TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Security {
    /// Starts plain and must switch to TLS before anything is sent.
    StartTls,
    Tls,
    None,
}

#[derive(Clone)]
pub struct Settings {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub login: Option<(String, String)>,
    /// Trusted besides the usual authorities, for a mail server with its own.
    pub ca_file: Option<PathBuf>,
    pub from: Mailbox,
    /// Where reports may be sent. Empty means anywhere.
    pub domains: Vec<String>,
    pub max_bytes: u64,
    /// How long to wait before trying again after a passing problem.
    pub retry_after: Duration,
}

impl Settings {
    /// Nothing without `REPORTER_SMTP_HOST`.
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        let Some(host) = get("REPORTER_SMTP_HOST") else { return Ok(None) };
        let (security, usual_port) = match get("REPORTER_SMTP_SECURITY").as_deref() {
            None | Some("starttls") => (Security::StartTls, 587),
            Some("tls") => (Security::Tls, 465),
            Some("none") => (Security::None, 25),
            Some(_) => return Err("REPORTER_SMTP_SECURITY must be starttls, tls or none".into()),
        };
        let login = match (get("REPORTER_SMTP_USER"), get("REPORTER_SMTP_PASSWORD")) {
            (Some(user), Some(password)) => Some((user, password)),
            (None, None) => None,
            _ => return Err("set both REPORTER_SMTP_USER and REPORTER_SMTP_PASSWORD".into()),
        };
        if login.is_some() && security == Security::None {
            return Err(
                "REPORTER_SMTP_SECURITY=none would send the mail password unprotected".into()
            );
        }
        let number = |name: &str, default: u64| match get(name) {
            Some(v) => v.parse().map_err(|_| format!("{name} must be a whole number")),
            None => Ok(default),
        };
        Ok(Some(Settings {
            host,
            port: number("REPORTER_SMTP_PORT", usual_port)?
                .try_into()
                .map_err(|_| "REPORTER_SMTP_PORT is too large")?,
            security,
            login,
            ca_file: get("REPORTER_SMTP_CA_FILE").map(Into::into),
            from: get("REPORTER_MAIL_FROM")
                .ok_or("REPORTER_MAIL_FROM is not set")?
                .parse()
                .map_err(|_| "REPORTER_MAIL_FROM must look like Reports <reports@example.com>")?,
            domains: get("REPORTER_MAIL_DOMAINS")
                .unwrap_or_default()
                .split(',')
                .map(|d| d.trim().trim_start_matches('@').to_lowercase())
                .filter(|d| !d.is_empty())
                .collect(),
            max_bytes: number("REPORTER_MAIL_MAX_MB", 15)?.max(1) * 1_000_000,
            retry_after: Duration::from_secs(30),
        }))
    }

    /// Checks an address typed by a person.
    pub fn recipient(&self, text: &str) -> Result<Address, String> {
        let address: Address =
            text.trim().parse().map_err(|_| format!("\"{text}\" is not an email address"))?;
        let domain = address.domain().to_lowercase();
        if self.domains.is_empty() || self.domains.contains(&domain) {
            Ok(address)
        } else {
            Err(format!("reports may not be sent to {domain}"))
        }
    }

    fn transport(&self, public_url: &str) -> Result<AsyncSmtpTransport<Tokio1Executor>, String> {
        let tls = || -> Result<TlsParameters, String> {
            let mut tls = TlsParameters::builder(self.host.clone());
            if let Some(path) = &self.ca_file {
                let fail = |e: String| format!("{}: {e}", path.display());
                let pem = std::fs::read(path).map_err(|e| fail(e.to_string()))?;
                let certificate = Certificate::from_pem(&pem).map_err(|e| fail(e.to_string()))?;
                tls = tls.add_root_certificate(certificate);
            }
            tls.build_rustls().map_err(|e| e.to_string())
        };
        let tls = match self.security {
            Security::StartTls => Tls::Required(tls()?),
            Security::Tls => Tls::Wrapper(tls()?),
            Security::None => Tls::None,
        };
        let mut transport = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&self.host)
            .port(self.port)
            .tls(tls)
            .timeout(Some(TIMEOUT));
        let name = public_url.split("://").last().and_then(|rest| rest.split([':', '/']).next());
        if let Some(name) = name.filter(|n| !n.is_empty()) {
            transport = transport.hello_name(ClientId::Domain(name.to_owned()));
        }
        if let Some((user, password)) = &self.login {
            transport = transport.credentials(Credentials::new(user.clone(), password.clone()));
        }
        Ok(transport.build())
    }
}

pub struct Mail {
    pub subject: String,
    pub text: String,
    pub file_name: String,
    pub content_type: &'static str,
    pub bytes: Vec<u8>,
}

/// Sends one message to each person, so that they do not see each other and one bad address
/// does not stop the rest. Returns the addresses that did not get it, with the reasons.
pub async fn send(
    settings: &Settings,
    public_url: &str,
    recipients: &[Address],
    mail: Mail,
) -> Result<Vec<(Address, String)>, String> {
    let transport = settings.transport(public_url)?;
    let content_type = ContentType::parse(mail.content_type).map_err(|e| e.to_string())?;
    let attachment = Attachment::new(one_line(&mail.file_name)).body(mail.bytes, content_type);
    let body = MultiPart::mixed().singlepart(SinglePart::plain(mail.text)).singlepart(attachment);
    let subject = one_line(&mail.subject);
    let mut waiting = recipients.to_vec();
    let mut refused = Vec::new();
    for attempt in 1..=ATTEMPTS {
        let mut again = Vec::new();
        for address in waiting {
            let message = Message::builder()
                .from(settings.from.clone())
                .to(Mailbox::new(None, address.clone()))
                .subject(subject.clone())
                // Mail without one looks like spam.
                .message_id(Some(format!(
                    "<{}@{}>",
                    uuid::Uuid::new_v4(),
                    settings.from.email.domain()
                )))
                .multipart(body.clone())
                .map_err(|e| e.to_string())?;
            let envelope = Envelope::new(Some(settings.from.email.clone()), vec![address.clone()])
                .map_err(|e| e.to_string())?;
            match transport.send_raw(&envelope, &message.formatted()).await {
                Ok(_) => {}
                Err(e) if is_final(&e) || attempt == ATTEMPTS => {
                    refused.push((address, describe(&e)));
                }
                Err(_) => again.push(address),
            }
        }
        waiting = again;
        if waiting.is_empty() {
            break;
        }
        tokio::time::sleep(settings.retry_after * attempt).await;
    }
    Ok(refused)
}

/// A wrong password, address or certificate stays wrong. Anything else may pass.
fn is_final(error: &lettre::transport::smtp::Error) -> bool {
    let mut causes = std::iter::successors(std::error::Error::source(error), |e| e.source());
    error.is_permanent()
        || error.is_tls()
        // Such as a server that does not offer encryption.
        || error.is_client()
        // How a failed certificate check is reported.
        || causes.any(|e| {
            e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == ErrorKind::InvalidData)
        })
}

/// The library's own message leaves out the cause.
fn describe(error: &lettre::transport::smtp::Error) -> String {
    let mut text = error.to_string();
    let mut cause = std::error::Error::source(error);
    while let Some(e) = cause {
        let more = e.to_string();
        if !text.contains(&more) {
            text = format!("{text}: {more}");
        }
        cause = e.source();
    }
    text
}

/// Headers end at a line break, so none may come from a name.
fn one_line(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(pairs: &[(&str, &str)]) -> Result<Option<Settings>, String> {
        Settings::from_env(|name| {
            pairs.iter().find(|(n, _)| *n == name).map(|(_, v)| (*v).to_owned())
        })
    }

    #[test]
    fn settings() {
        assert!(read(&[]).unwrap().is_none());
        let host = ("REPORTER_SMTP_HOST", "mail.example.com");
        let from = ("REPORTER_MAIL_FROM", "Reports <reports@example.com>");
        let usual = read(&[host, from]).unwrap().unwrap();
        assert!(usual.security == Security::StartTls && usual.port == 587);
        assert!(usual.recipient("anyone@elsewhere.org").is_ok());
        let limited = read(&[host, from, ("REPORTER_MAIL_DOMAINS", "Example.com, @b.org")]);
        let limited = limited.unwrap().unwrap();
        assert!(limited.recipient("a@EXAMPLE.com").is_ok() && limited.recipient("a@b.org").is_ok());
        for bad in ["a@elsewhere.org", "a@sub.example.com", "a@example.com.evil.org", "nobody"] {
            assert!(limited.recipient(bad).is_err(), "{bad}");
        }
        let error = |pairs: &[_]| read(pairs).err().unwrap();
        assert!(error(&[host]).contains("REPORTER_MAIL_FROM"));
        let (user, password) = (("REPORTER_SMTP_USER", "u"), ("REPORTER_SMTP_PASSWORD", "p"));
        assert!(error(&[host, from, user]).contains("both"));
        let plain = ("REPORTER_SMTP_SECURITY", "none");
        assert!(error(&[host, from, user, password, plain]).contains("unprotected"));
        assert!(error(&[host, from, ("REPORTER_SMTP_SECURITY", "maybe")]).contains("starttls"));
    }
}
