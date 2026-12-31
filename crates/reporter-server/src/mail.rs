//! Sending finished reports by email.

use crate::microsoft::{Access, Pace, Tokens};
use lettre::address::Envelope;
use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::AsyncSmtpTransportBuilder;
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::client::{Certificate, Tls, TlsParameters};
use lettre::transport::smtp::extension::ClientId;
use lettre::{Address, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use serde::{Deserialize, Serialize};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// How often a message is tried while the problem may pass.
pub const ATTEMPTS: u32 = 3;
const TIMEOUT: Duration = Duration::from_secs(60);

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[cfg_attr(feature = "types", ts(rename = "MailSecurity"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// Starts plain and must switch to TLS before anything is sent.
    StartTls,
    Tls,
    /// Only for a server on the same machine or network.
    None,
}

/// How to sign in at the mail server.
#[derive(Clone)]
pub enum Login {
    Password { user: String, password: String },
    Microsoft { mailbox: String, access: Access, tokens: Arc<Tokens> },
}

#[derive(Clone)]
pub struct Settings {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub login: Option<Login>,
    /// Trusted besides the usual authorities, for a mail server with its own.
    pub ca_file: Option<PathBuf>,
    pub from: Mailbox,
    /// Where reports may be sent. Empty means anywhere.
    pub domains: Vec<String>,
    pub max_bytes: u64,
    /// How long to wait before trying again after a passing problem.
    pub retry_after: Duration,
    /// For a server that takes only so many messages in a minute: the time between them.
    pub pace: Option<(Duration, Arc<Pace>)>,
}

impl Settings {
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

    /// Everything except for signing in.
    fn transport(&self, public_url: &str) -> Result<AsyncSmtpTransportBuilder, String> {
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
        Ok(transport)
    }

    /// Each message has a connection of its own, and a token may end between two of them.
    async fn sign_in(
        &self,
        transport: AsyncSmtpTransportBuilder,
    ) -> Result<AsyncSmtpTransport<Tokio1Executor>, Failure> {
        let transport = match &self.login {
            None => transport,
            Some(Login::Password { user, password }) => {
                transport.credentials(Credentials::new(user.clone(), password.clone()))
            }
            Some(Login::Microsoft { mailbox, access, tokens }) => transport
                .credentials(Credentials::new(mailbox.clone(), tokens.get(access).await?))
                .authentication(vec![Mechanism::Xoauth2]),
        };
        Ok(transport.build())
    }

    /// What went wrong, in words that help.
    async fn explain(&self, error: &lettre::transport::smtp::Error) -> String {
        let text = describe(error);
        if let Some(Login::Microsoft { tokens, .. }) = &self.login
            && error.status().is_some_and(|code| u16::from(code) == 535)
        {
            tokens.forget().await;
            // With 5.7.139, Microsoft says itself that the mailbox does not allow this.
            if text.contains("5.7.3") {
                return format!(
                    "Microsoft knows the app but does not let it use this mailbox; check the \
                     permission SMTP.SendAsApp and the commands in the setup guide ({text})"
                );
            }
        }
        text
    }

    /// Connects and signs in, without sending anything.
    pub async fn test(&self, public_url: &str) -> Result<(), String> {
        if let Some(Login::Microsoft { tokens, .. }) = &self.login {
            // The rights of the app may just have been corrected.
            tokens.forget().await;
        }
        let transport = self.sign_in(self.transport(public_url)?).await.map_err(|e| e.why)?;
        match transport.test_connection().await {
            Ok(true) => Ok(()),
            Ok(false) => Err("it closed the connection".into()),
            Err(e) => Err(self.explain(&e).await),
        }
    }
}

pub struct Mail {
    pub subject: String,
    pub text: String,
    pub file_name: String,
    pub content_type: &'static str,
    pub bytes: Vec<u8>,
}

/// A message that is ready for any number of people.
pub struct Letter {
    subject: String,
    body: MultiPart,
}

impl TryFrom<Mail> for Letter {
    type Error = String;

    fn try_from(mail: Mail) -> Result<Self, String> {
        let content_type = ContentType::parse(mail.content_type).map_err(|e| e.to_string())?;
        let attachment = Attachment::new(one_line(&mail.file_name)).body(mail.bytes, content_type);
        let text = SinglePart::plain(mail.text);
        let body = MultiPart::mixed().singlepart(text).singlepart(attachment);
        Ok(Letter { subject: one_line(&mail.subject), body })
    }
}

/// Why a message was not sent.
#[derive(Debug)]
pub struct Failure {
    pub why: String,
    /// Whether it may work later.
    pub passing: bool,
    /// Whether the mail server works, and only this address does not.
    pub address: bool,
}

pub struct Sender<'a> {
    settings: &'a Settings,
    transport: AsyncSmtpTransportBuilder,
}

impl<'a> Sender<'a> {
    pub fn new(settings: &'a Settings, public_url: &str) -> Result<Self, String> {
        Ok(Sender { settings, transport: settings.transport(public_url)? })
    }

    /// Waits until the server takes another message.
    pub async fn turn(&self) {
        if let Some((apart, pace)) = &self.settings.pace {
            pace.turn(*apart).await;
        }
    }

    /// Tries once, after `turn`. With the same `id`, mailboxes recognize a message that they already have.
    pub async fn attempt(&self, id: Uuid, to: &Address, letter: &Letter) -> Result<(), Failure> {
        let from = &self.settings.from;
        let wrong = |why: String| Failure { why, passing: false, address: false };
        let message = Message::builder()
            .from(from.clone())
            .to(Mailbox::new(None, to.clone()))
            .subject(letter.subject.clone())
            // Mail without one looks like spam.
            .message_id(Some(format!("<{id}@{}>", from.email.domain())))
            .multipart(letter.body.clone())
            .map_err(|e| wrong(e.to_string()))?;
        let envelope = Envelope::new(Some(from.email.clone()), vec![to.clone()])
            .map_err(|e| wrong(e.to_string()))?;
        let transport = self.settings.sign_in(self.transport.clone()).await?;
        match transport.send_raw(&envelope, &message.formatted()).await {
            Ok(_) => Ok(()),
            Err(e) => Err(Failure {
                why: self.settings.explain(&e).await,
                passing: !is_final(&e),
                // 550 to 553 are about the mailbox.
                address: e.status().is_some_and(|code| (550..=553).contains(&u16::from(code))),
            }),
        }
    }
}

/// Sends one message to each person, so that they do not see each other and one bad address
/// does not stop the rest. Returns the addresses that did not get it, with the reasons.
pub async fn send(
    settings: &Settings,
    public_url: &str,
    recipients: &[Address],
    mail: Mail,
) -> Result<Vec<(Address, String)>, String> {
    let sender = Sender::new(settings, public_url)?;
    let letter = Letter::try_from(mail)?;
    let mut waiting: Vec<_> = recipients.iter().map(|to| (Uuid::new_v4(), to.clone())).collect();
    let mut refused = Vec::new();
    for attempt in 1..=ATTEMPTS {
        let mut again = Vec::new();
        for (id, address) in waiting {
            sender.turn().await;
            match sender.attempt(id, &address, &letter).await {
                Ok(()) => {}
                Err(e) if !e.passing || attempt == ATTEMPTS => refused.push((address, e.why)),
                Err(_) => again.push((id, address)),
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

    #[test]
    fn where_reports_may_go() {
        let mut settings = Settings {
            host: "mail.example.com".into(),
            port: 587,
            security: Security::StartTls,
            login: None,
            ca_file: None,
            from: "Reports <reports@example.com>".parse().unwrap(),
            domains: Vec::new(),
            max_bytes: 1,
            retry_after: Duration::ZERO,
            pace: None,
        };
        assert!(settings.recipient("anyone@elsewhere.org").is_ok());
        settings.domains = vec!["example.com".into(), "b.org".into()];
        assert!(
            settings.recipient("a@EXAMPLE.com").is_ok() && settings.recipient("a@b.org").is_ok()
        );
        for bad in ["a@elsewhere.org", "a@sub.example.com", "a@example.com.evil.org", "nobody"] {
            assert!(settings.recipient(bad).is_err(), "{bad}");
        }
    }
}
