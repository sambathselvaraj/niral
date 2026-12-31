//! Signing in at the mail server of Microsoft 365. It is about to take no passwords any more.
//! Instead an app of the organization gets a token that works for a short time.

use crate::ai::talk;
use crate::error::{ApiError, ApiResult};
use crate::mail::{Failure, Security};
use crate::sso::reasons;
use crate::sso_settings::clean_tenant;
use openidconnect::url::form_urlencoded;
use serde::{Deserialize, Serialize};
use sqlx::types::Uuid;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

/// Where Microsoft is. Admins never choose this, so that secrets and tokens only go there.
#[derive(Clone)]
pub struct Places {
    pub login: String,
    pub host: String,
    pub port: u16,
    pub security: Security,
    /// The time from one message to the next. A mailbox may send 30 in a minute.
    pub pace: Duration,
}

impl Default for Places {
    fn default() -> Self {
        Places {
            login: "https://login.microsoftonline.com".into(),
            host: "smtp.office365.com".into(),
            port: 587,
            security: Security::StartTls,
            pace: Duration::from_millis(2100),
        }
    }
}

const SCOPE: &str = "https://outlook.office365.com/.default";
/// A token is replaced this long before it ends, because a large file takes a while to send.
const EARLY: Duration = Duration::from_secs(300);

/// The app that sends, as registered in Microsoft Entra.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MicrosoftApp {
    pub tenant: String,
    pub client_id: String,
}

impl MicrosoftApp {
    /// In one form, or why it cannot be used.
    pub fn checked(self) -> ApiResult<Self> {
        let client_id = Uuid::parse_str(self.client_id.trim()).map_err(|_| {
            let message = "the application ID looks like 00000000-0000-0000-0000-000000000000";
            ApiError::Invalid(message.into())
        })?;
        Ok(MicrosoftApp { tenant: clean_tenant(&self.tenant)?, client_id: client_id.to_string() })
    }
}

/// The app with its secret.
#[derive(Clone, PartialEq)]
pub struct Access {
    pub login: String,
    pub app: MicrosoftApp,
    pub secret: String,
}

struct Token {
    of: Access,
    text: String,
    until: Instant,
}

/// The token in use.
#[derive(Default)]
pub struct Tokens(Mutex<Option<Token>>);

impl Tokens {
    /// One that works for the next minutes. Others wait instead of asking for one as well.
    pub async fn get(&self, access: &Access) -> Result<String, Failure> {
        let mut kept = self.0.lock().await;
        if let Some(token) = kept.as_ref().filter(|t| t.of == *access && t.until > Instant::now()) {
            return Ok(token.text.clone());
        }
        let (text, lasts) = access.ask().await?;
        let until = Instant::now() + lasts.saturating_sub(EARLY);
        *kept = Some(Token { of: access.clone(), text: text.clone(), until });
        Ok(text)
    }

    /// For when it was refused, or when the rights of the app may have changed. A token has
    /// the rights of the moment it was made.
    pub async fn forget(&self) {
        *self.0.lock().await = None;
    }
}

#[derive(Deserialize)]
struct Answer {
    access_token: String,
    expires_in: u64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Refusal {
    error: String,
    error_description: String,
    error_codes: Vec<u32>,
}

impl Access {
    async fn ask(&self) -> Result<(String, Duration), Failure> {
        let lost = |why: String| Failure {
            why: format!("Microsoft cannot be reached: {why}"),
            passing: true,
            address: false,
        };
        let web = talk::builder().map_err(lost)?.timeout(Duration::from_secs(15)).build();
        let web = web.map_err(|e| lost(reasons(&e)))?;
        let body = form_urlencoded::Serializer::new(String::new())
            .append_pair("grant_type", "client_credentials")
            .append_pair("client_id", &self.app.client_id)
            .append_pair("client_secret", &self.secret)
            .append_pair("scope", SCOPE)
            .finish();
        let reply = web
            .post(format!("{}/{}/oauth2/v2.0/token", self.login, self.app.tenant))
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .map_err(|e| lost(reasons(&e)))?;
        let status = reply.status();
        let text = reply.text().await.map_err(|e| lost(reasons(&e)))?;
        if status.is_success() {
            let answer: Answer = serde_json::from_str(&text)
                .map_err(|_| lost("its answer cannot be understood".into()))?;
            return Ok((answer.access_token, Duration::from_secs(answer.expires_in)));
        }
        let refusal: Refusal = serde_json::from_str(&text).unwrap_or_default();
        Err(Failure {
            why: refusal.explain(status.as_u16()),
            passing: status.is_server_error() || status.as_u16() == 429,
            address: false,
        })
    }
}

impl Refusal {
    fn explain(&self, status: u16) -> String {
        let known = self.error_codes.iter().find_map(|code| {
            Some(match code {
                7000215 => {
                    "the client secret is wrong; copy its value from Microsoft, and not its ID"
                }
                7000222 => "the client secret has expired; make a new one at Microsoft",
                700016 => "Microsoft does not know this application ID in this tenant",
                90002 => "Microsoft does not know this tenant ID",
                _ => return None,
            })
        });
        // What follows is only for Microsoft's support.
        let said = self.error_description.split(" Trace ID:").next().unwrap_or_default();
        let said: String = said.lines().next().unwrap_or_default().chars().take(300).collect();
        match known {
            Some(known) => format!("{known} ({})", said.split(':').next().unwrap_or_default()),
            None if !said.is_empty() => format!("Microsoft refused the sign-in: {said}"),
            None if !self.error.is_empty() => {
                format!("Microsoft refused the sign-in: {}", self.error)
            }
            None => format!("Microsoft refused the sign-in with status {status}"),
        }
    }
}

/// Keeps messages apart in time, for all schedules together.
#[derive(Default)]
pub struct Pace(Mutex<Option<Instant>>);

impl Pace {
    pub async fn turn(&self, apart: Duration) {
        let mut last = self.0.lock().await;
        if let Some(last) = *last {
            tokio::time::sleep_until((last + apart).into()).await;
        }
        *last = Some(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_say_what_to_do() {
        let explain = |text: &str| serde_json::from_str::<Refusal>(text).unwrap().explain(400);
        let wrong = explain(
            r#"{"error":"invalid_client","error_codes":[7000215],"error_description":
            "AADSTS7000215: Invalid client secret provided. Trace ID: 1 Correlation ID: 2"}"#,
        );
        assert!(wrong.contains("not its ID (AADSTS7000215)"), "{wrong}");
        let other = explain(
            r#"{"error":"x","error_codes":[1],"error_description":"AADSTS1: Odd. Trace ID: 1"}"#,
        );
        assert_eq!(other, "Microsoft refused the sign-in: AADSTS1: Odd.");
        assert_eq!(explain("{}"), "Microsoft refused the sign-in with status 400");
    }
}
