//! The mail server that admins set up in the app. Its password is stored encrypted and never
//! leaves the server again, except to the mail server.

use crate::auth::User;
use crate::error::{ApiError, ApiResult};
use crate::mail::{Login, Security, Settings};
use crate::microsoft::{Access, MicrosoftApp, Places};
use crate::{App, crypto, sso_settings};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use lettre::Address;
use lettre::message::Mailbox;
use serde::{Deserialize, Serialize};
use sqlx::types::{Json as Db, Uuid};
use std::sync::Arc;
use std::time::Duration;

const MAX_MB: u32 = 100;

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MailServer {
    host: String,
    port: u16,
    security: Security,
    /// Nothing for a server that asks for no sign-in.
    user: Option<String>,
    /// The sender, such as `Reports <reports@example.com>`.
    from: String,
    /// Where reports may be sent. Empty means anywhere.
    domains: Vec<String>,
    /// The largest file to send.
    max_mb: u32,
    /// Signs in at Microsoft 365 as this app, with its secret instead of a password. The
    /// server is then always Microsoft's, and `user` is the mailbox that sends.
    #[serde(default)]
    microsoft: Option<MicrosoftApp>,
}

impl MailServer {
    /// Without stray spaces, or why it cannot be used.
    fn checked(mut self, places: &Places) -> ApiResult<Self> {
        let microsoft = self.microsoft.take().map(MicrosoftApp::checked).transpose()?;
        if microsoft.is_some() {
            self.host = places.host.clone();
            self.port = places.port;
            self.security = places.security;
        }
        let bad = |why: &str| Err(ApiError::Invalid(why.into()));
        let host = self.host.trim().to_owned();
        let good = |c: char| c.is_ascii_alphanumeric() || "-_.:".contains(c);
        if host.is_empty() || host.len() > 253 || !host.chars().all(good) {
            return bad("the mail server looks like smtp.example.com");
        }
        if self.port == 0 {
            return bad("the port is a number from 1 to 65535");
        }
        let user = self.user.map(|u| u.trim().to_owned()).filter(|u| !u.is_empty());
        if user.as_ref().is_some_and(|u| u.len() > 300 || u.chars().any(char::is_control)) {
            return bad("the username is not valid");
        }
        if microsoft.is_some() && !user.as_ref().is_some_and(|u| u.parse::<Address>().is_ok()) {
            return bad("the mailbox is an email address like reports@example.com");
        }
        if microsoft.is_none() && user.is_some() && self.security == Security::None {
            return bad("without encryption the mail password would be sent unprotected");
        }
        let from = self.from.trim().to_owned();
        if from.len() > 300 || from.chars().any(char::is_control) || sender(&from).is_err() {
            return bad("the sender must look like Reports <reports@example.com>");
        }
        if !(1..=MAX_MB).contains(&self.max_mb) {
            return Err(ApiError::Invalid(format!("the largest file can have 1 to {MAX_MB} MB")));
        }
        let domains = sso_settings::clean_domains(self.domains)?;
        Ok(MailServer { host, user, from, domains, microsoft, ..self })
    }

    /// Whether a password or secret for one of them is meant for the other as well.
    fn shares_secret(&self, other: &Self) -> bool {
        match (&self.microsoft, &other.microsoft) {
            (None, None) => {
                (&self.host, self.port, &self.user) == (&other.host, other.port, &other.user)
            }
            (own, others) => own == others,
        }
    }

    fn signs_in_like(&self, other: &Self) -> bool {
        let part = |s: &Self| (s.port, s.security);
        self.shares_secret(other)
            && part(self) == part(other)
            && (&self.host, &self.user) == (&other.host, &other.user)
    }

    /// Ready to send with.
    fn settings(&self, app: &App, secret: String) -> Result<Settings, String> {
        let places = &app.config.microsoft;
        let login = self.user.clone().map(|user| match &self.microsoft {
            None => Login::Password { user, password: secret },
            Some(of) => Login::Microsoft {
                mailbox: user,
                access: Access { login: places.login.clone(), app: of.clone(), secret },
                tokens: app.microsoft.clone(),
            },
        });
        // Also for those who still sign in there with a password.
        let limited = self.host.eq_ignore_ascii_case(&places.host);
        Ok(Settings {
            host: self.host.clone(),
            port: self.port,
            security: self.security,
            login,
            ca_file: app.config.mail_ca_file.clone(),
            from: sender(&self.from)?,
            domains: self.domains.clone(),
            max_bytes: u64::from(self.max_mb) * 1_000_000,
            retry_after: app.config.mail_retry_after,
            pace: limited.then(|| (places.pace, app.mail_pace.clone())),
        })
    }
}

fn sender(text: &str) -> Result<Mailbox, String> {
    text.parse().map_err(|_| format!("{text:?} is not a sender"))
}

#[derive(sqlx::FromRow)]
struct Row {
    enabled: bool,
    server: Option<Db<MailServer>>,
    secret: Option<Vec<u8>>,
    revision: Uuid,
}

/// Ties the encrypted password to its use.
const OWNER: &[u8] = b"mail";

impl Row {
    async fn load(app: &App) -> ApiResult<Self> {
        let sql = "SELECT enabled, server, secret, revision FROM mail_settings";
        Ok(sqlx::query_as(sql).fetch_one(&app.db).await?)
    }

    /// The password, or nothing if none is needed.
    fn open(&self, app: &App) -> Result<String, String> {
        match &self.secret {
            Some(secret) => crypto::decrypt(&app.config.secret_key, OWNER, secret),
            None => Ok(String::new()),
        }
    }
}

/// The settings of this moment, or nothing if this server cannot send email. That is also so
/// when the password cannot be read any more, which admins see on the page with the settings.
pub async fn active(app: &App) -> ApiResult<Option<Settings>> {
    let row = Row::load(app).await?;
    let (true, Some(Db(server)), Ok(password)) = (row.enabled, &row.server, row.open(app)) else {
        return Ok(None);
    };
    server.settings(app, password).map(Some).map_err(ApiError::Internal)
}

/// Never includes the password.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize)]
pub struct MailSettings {
    enabled: bool,
    server: Option<MailServer>,
    /// The stored password cannot be read, because the key of the server was changed.
    secret_lost: bool,
    /// Has to be sent back, so that nobody overwrites the changes of someone else.
    revision: Uuid,
}

pub async fn show(State(app): State<Arc<App>>, user: User) -> ApiResult<Json<MailSettings>> {
    user.need_admin()?;
    let row = Row::load(&app).await?;
    Ok(Json(MailSettings {
        secret_lost: row.open(&app).is_err(),
        enabled: row.enabled,
        server: row.server.map(|s| s.0),
        revision: row.revision,
    }))
}

#[derive(Deserialize)]
pub struct Form {
    enabled: bool,
    /// Nothing forgets the server and its password.
    server: Option<MailServer>,
    /// Absent keeps the stored one.
    password: Option<String>,
    revision: Uuid,
}

pub async fn save(
    State(app): State<Arc<App>>,
    user: User,
    Json(form): Json<Form>,
) -> ApiResult<StatusCode> {
    user.need_admin()?;
    let old = Row::load(&app).await?;
    let before = old.server.as_ref().map(|s| &s.0);
    let server = form.server.map(|s| s.checked(&app.config.microsoft)).transpose()?;
    if form.enabled && server.is_none() {
        return Err(ApiError::Invalid("enter the mail server".into()));
    }
    let what = match server.as_ref().map(|s| &s.microsoft) {
        Some(Some(_)) => "client secret",
        _ => "password of the mail account",
    };
    let given = form.password.filter(|p| !p.is_empty());
    let new_password = given.is_some();
    let password = match (&server, given) {
        (Some(MailServer { user: Some(_), .. }), Some(password)) => {
            if password.len() > 5000 {
                return Err(ApiError::Invalid(format!("the {what} is too long")));
            }
            Some(password)
        }
        (Some(new @ MailServer { user: Some(_), .. }), None) => match before {
            Some(before) if new.shares_secret(before) => {
                Some(old.open(&app).map_err(ApiError::Invalid)?)
            }
            // Otherwise a stored password could be sent to a server of someone's choosing.
            Some(MailServer { user: Some(_), .. }) => {
                return Err(ApiError::Invalid(format!(
                    "enter the {what} again, because the stored one belongs to the old settings"
                )));
            }
            _ => return Err(ApiError::Invalid(format!("enter the {what}"))),
        },
        _ => None,
    };
    let secret = password
        .as_ref()
        .map(|p| crypto::encrypt(&app.config.secret_key, OWNER, p))
        .transpose()
        .map_err(ApiError::Internal)?;
    if let Some(server) = server.as_ref().filter(|_| form.enabled) {
        // Who may get reports can be changed while the mail server is away.
        let same = before.is_some_and(|b| server.signs_in_like(b));
        if new_password || !same || !old.enabled {
            // A mistake shows here, and not when the first report is due.
            try_out(&app, server, password.unwrap_or_default()).await?;
        }
    }
    let sql = "UPDATE mail_settings SET enabled = $1, server = $2, secret = $3,
        revision = gen_random_uuid() WHERE revision = $4 AND revision = $5";
    let done = sqlx::query(sql)
        .bind(form.enabled)
        .bind(server.map(Db))
        .bind(secret)
        .bind(form.revision)
        // What was read above, or this could bring back a password that was just replaced.
        .bind(old.revision)
        .execute(&app.db)
        .await?;
    if done.rows_affected() == 0 {
        return Err(ApiError::Conflict(
            "someone else changed these settings at the same time; load the page again".into(),
        ));
    }
    let state = if form.enabled { "on" } else { "off" };
    tracing::info!("{:?} saved the mail settings: {state}", user.username);
    Ok(StatusCode::NO_CONTENT)
}

/// Connects and signs in, without sending anything.
async fn try_out(app: &App, server: &MailServer, password: String) -> ApiResult<()> {
    let settings = server.settings(app, password).map_err(ApiError::Invalid)?;
    let test = settings.test(&app.config.public_url);
    let why = match tokio::time::timeout(Duration::from_secs(20), test).await {
        Ok(Ok(())) => return Ok(()),
        Ok(Err(why)) => why,
        Err(_) => "there was no answer in 20 seconds".into(),
    };
    Err(ApiError::Invalid(format!(
        "the mail server does not work with these settings; check them, or save them turned off: {why}"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_admins_may_enter() {
        let good = MailServer {
            host: " smtp.example.com ".into(),
            port: 587,
            security: Security::StartTls,
            user: Some(" ".into()),
            from: " Reports <reports@example.com> ".into(),
            domains: vec!["@Example.com".into(), "example.com".into(), "".into()],
            max_mb: 15,
            microsoft: None,
        };
        let places = Places::default();
        let done = good.clone().checked(&places).unwrap();
        assert_eq!((done.host.as_str(), &done.user), ("smtp.example.com", &None));
        assert_eq!(done.domains, ["example.com"]);
        let anywhere = MailServer { domains: vec![], ..good.clone() };
        assert!(anywhere.checked(&places).unwrap().domains.is_empty());

        let refused = |change: fn(&mut MailServer), why: &str| {
            let mut server = good.clone();
            change(&mut server);
            let error = server.checked(&places).unwrap_err().to_string();
            assert!(error.contains(why), "{error}");
        };
        refused(|s| s.host = "".into(), "smtp.example.com");
        refused(|s| s.host = "smtp://example.com".into(), "smtp.example.com");
        refused(|s| s.port = 0, "port");
        refused(|s| s.user = Some("a\nb".into()), "username");
        refused(|s| s.from = "Reports".into(), "sender");
        refused(|s| s.from = "R\r\nBcc: x@evil.org <a@example.com>".into(), "sender");
        refused(|s| s.domains = vec!["a b.com".into()], "domain");
        refused(|s| s.max_mb = 0, "1 to 100");
        refused(
            |s| {
                s.user = Some("u".into());
                s.security = Security::None;
            },
            "unprotected",
        );

        // As stored before there was a choice.
        let old = r#"{"host": "a", "port": 25, "security": "none", "user": null,
                      "from": "a@example.com", "domains": [], "max_mb": 1}"#;
        assert_eq!(serde_json::from_str::<MailServer>(old).unwrap().microsoft, None);

        // Nobody chooses where the secret of the app goes.
        let id = "6731DE76-14a6-49ae-97bc-6eba6914391e";
        let app = |tenant: &str| MicrosoftApp { tenant: tenant.into(), client_id: id.into() };
        let microsoft = MailServer {
            host: "smtp.evil.org".into(),
            port: 25,
            security: Security::None,
            user: Some("reports@example.com".into()),
            microsoft: Some(app(id)),
            ..good.clone()
        };
        let done = microsoft.clone().checked(&places).unwrap();
        let place = (done.host.as_str(), done.port, done.security);
        assert_eq!(place, ("smtp.office365.com", 587, Security::StartTls));
        assert_eq!(done.microsoft, Some(app(id).checked().unwrap()));
        assert!(!done.shares_secret(&MailServer { microsoft: None, ..done.clone() }));
        for (change, why) in [
            (MailServer { user: None, ..microsoft.clone() }, "mailbox"),
            (MailServer { microsoft: Some(app("common")), ..microsoft.clone() }, "tenant ID"),
        ] {
            let error = change.checked(&places).unwrap_err().to_string();
            assert!(error.contains(why), "{error}");
        }
    }
}
