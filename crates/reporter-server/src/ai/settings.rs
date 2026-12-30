//! What admins choose for AI. Credentials are stored encrypted and never leave the server again,
//! except to the provider.

use super::address;
use super::talk::{Halt, Rules, Say, Talk};
use crate::auth::User;
use crate::error::{ApiError, ApiResult};
use crate::{App, crypto};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use sqlx::types::{Json as Db, Uuid};
use std::sync::Arc;
use std::time::Duration;

/// How the server signs in to Amazon Bedrock.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "how", rename_all = "snake_case")]
pub enum BedrockSignIn {
    ApiKey,
    /// The secret belongs to this key of an AWS user.
    AccessKey {
        id: String,
    },
    /// Whatever AWS credentials the server itself runs with. There is no secret.
    Server,
}

/// Whose model the assistant uses. Admins never choose an address, so credentials only go to
/// the provider.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "provider", rename_all = "snake_case")]
pub enum AiProvider {
    Anthropic {
        model: String,
    },
    Bedrock {
        model: String,
        region: String,
        sign_in: BedrockSignIn,
    },
    OpenAi {
        model: String,
    },
    Gemini {
        model: String,
    },
    /// Claude Code on this server, with the sign-in of a person. Only they may use it, so the
    /// server fills in who turned it on.
    ClaudeCode {
        model: String,
        #[serde(default)]
        person: Option<Uuid>,
    },
}

impl AiProvider {
    pub fn name(&self) -> &'static str {
        match self {
            AiProvider::Anthropic { .. } => "Anthropic",
            AiProvider::Bedrock { .. } => "Amazon Bedrock",
            AiProvider::OpenAi { .. } => "OpenAI",
            AiProvider::Gemini { .. } => "Google",
            AiProvider::ClaudeCode { .. } => "Anthropic, through Claude Code",
        }
    }

    pub fn model(&self) -> &str {
        match self {
            AiProvider::Anthropic { model }
            | AiProvider::Bedrock { model, .. }
            | AiProvider::OpenAi { model }
            | AiProvider::Gemini { model }
            | AiProvider::ClaudeCode { model, .. } => model,
        }
    }

    fn needs_secret(&self) -> bool {
        !matches!(
            self,
            AiProvider::Bedrock { sign_in: BedrockSignIn::Server, .. }
                | AiProvider::ClaudeCode { .. }
        )
    }

    pub fn is_for(&self, user: Uuid) -> bool {
        !matches!(self, AiProvider::ClaudeCode { person, .. } if *person != Some(user))
    }

    /// Whether a secret for one of them is meant for the other as well.
    fn shares_secret(&self, other: &Self) -> bool {
        match (self, other) {
            (AiProvider::Bedrock { sign_in: a, .. }, AiProvider::Bedrock { sign_in: b, .. }) => {
                a == b
            }
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }

    /// Without stray spaces, or why it cannot be used.
    fn checked(mut self) -> ApiResult<Self> {
        let bad = |why: &str| Err(ApiError::Invalid(why.into()));
        let plain = |text: &str, extra: &str| {
            let good = |c: char| c.is_ascii_alphanumeric() || extra.contains(c);
            !text.is_empty() && text.len() <= 300 && text.chars().all(good)
        };
        if let AiProvider::Bedrock { region, sign_in, .. } = &mut self {
            *region = region.trim().to_lowercase();
            // It becomes a part of the address.
            if !plain(region, "-") {
                return bad("the AWS region looks like us-east-1");
            }
            if let BedrockSignIn::AccessKey { id } = sign_in {
                *id = id.trim().to_owned();
                if !plain(id, "") {
                    return bad("the access key ID is missing or not valid");
                }
            }
        }
        match &mut self {
            AiProvider::Anthropic { model }
            | AiProvider::Bedrock { model, .. }
            | AiProvider::OpenAi { model }
            | AiProvider::Gemini { model }
            | AiProvider::ClaudeCode { model, .. } => {
                *model = model.trim().to_owned();
                if !plain(model, "-._:/") {
                    return bad("the name of the model is missing or not valid");
                }
            }
        }
        Ok(self)
    }
}

#[derive(sqlx::FromRow)]
pub struct Row {
    pub mcp_enabled: bool,
    pub mcp_rows: bool,
    pub assistant_enabled: bool,
    pub assistant_rows: bool,
    pub provider: Option<Db<AiProvider>>,
    secret: Option<Vec<u8>>,
    pub revision: Uuid,
}

/// Ties the encrypted secret to its use.
const OWNER: &[u8] = b"ai:assistant";

impl Row {
    pub async fn load(app: &App) -> ApiResult<Self> {
        let sql = "SELECT mcp_enabled, mcp_rows, assistant_enabled, assistant_rows, provider,
            secret, revision FROM ai_settings";
        Ok(sqlx::query_as(sql).fetch_one(&app.db).await?)
    }

    /// The secret, or nothing if none is needed.
    pub fn open(&self, app: &App) -> Result<String, String> {
        match &self.secret {
            Some(secret) => crypto::decrypt(&app.config.secret_key, OWNER, secret),
            None => Ok(String::new()),
        }
    }
}

/// Never includes the secret.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize)]
pub struct AiSettings {
    /// Whether AI tools may connect, and see rows of data.
    mcp_enabled: bool,
    mcp_rows: bool,
    /// Where they connect to.
    address: String,
    /// The same for the assistant in the designer.
    assistant_enabled: bool,
    assistant_rows: bool,
    provider: Option<AiProvider>,
    /// The stored secret cannot be read, because the key of the server was changed.
    secret_lost: bool,
    /// This server can use Claude Code.
    claude_code: bool,
    /// Has to be sent back, so that nobody overwrites the changes of someone else.
    revision: Uuid,
}

pub async fn show(State(app): State<Arc<App>>, user: User) -> ApiResult<Json<AiSettings>> {
    user.need_admin()?;
    let row = Row::load(&app).await?;
    Ok(Json(AiSettings {
        secret_lost: row.open(&app).is_err(),
        mcp_enabled: row.mcp_enabled,
        mcp_rows: row.mcp_rows,
        address: address(&app),
        assistant_enabled: row.assistant_enabled,
        assistant_rows: row.assistant_rows,
        provider: row.provider.map(|p| p.0),
        claude_code: app.config.claude_code.is_some(),
        revision: row.revision,
    }))
}

#[derive(Deserialize)]
pub struct Form {
    mcp_enabled: bool,
    mcp_rows: bool,
    assistant_enabled: bool,
    assistant_rows: bool,
    provider: Option<AiProvider>,
    /// Absent keeps the stored one.
    secret: Option<String>,
    revision: Uuid,
}

pub async fn save(
    State(app): State<Arc<App>>,
    user: User,
    Json(form): Json<Form>,
) -> ApiResult<StatusCode> {
    user.need_admin()?;
    let old = Row::load(&app).await?;
    let mut provider = form.provider.map(AiProvider::checked).transpose()?;
    if let Some(AiProvider::ClaudeCode { person, .. }) = &mut provider {
        if app.config.claude_code.is_none() {
            let why = "Claude Code is not set up on this server; see REPORTER_CLAUDE_CODE";
            return Err(ApiError::Invalid(why.into()));
        }
        *person = match old.provider.as_ref().map(|p| &p.0) {
            // Someone else saving these settings does not get to use it.
            Some(AiProvider::ClaudeCode { person, .. }) if old.assistant_enabled => *person,
            _ => Some(user.id),
        };
    }
    let given = form.secret.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    let new_secret = given.is_some();
    let seal = |secret: String| {
        crypto::encrypt(&app.config.secret_key, OWNER, &secret).map_err(ApiError::Internal)
    };
    let secret = match (&provider, given, &old.provider) {
        (None, ..) => {
            if form.assistant_enabled {
                return Err(ApiError::Invalid("choose a provider for the assistant".into()));
            }
            None
        }
        (Some(new), ..) if !new.needs_secret() => None,
        (_, Some(secret), _) if secret.len() > 5000 => {
            return Err(ApiError::Invalid("the key is too long".into()));
        }
        (_, Some(secret), _) => Some(seal(secret)?),
        // Otherwise a stored secret could be sent to a place it was not entered for.
        (Some(new), None, Some(before)) if new.shares_secret(&before.0) => old.secret.clone(),
        _ => return Err(ApiError::Invalid("enter the key for this provider".into())),
    };
    let row = Row {
        mcp_enabled: form.mcp_enabled,
        mcp_rows: form.mcp_rows,
        assistant_enabled: form.assistant_enabled,
        assistant_rows: form.assistant_rows,
        provider: provider.map(Db),
        secret,
        revision: form.revision,
    };
    let changed = new_secret || row.provider != old.provider || !old.assistant_enabled;
    if row.assistant_enabled && changed {
        // A mistake shows here, and not when the first person asks for something.
        try_out(&app, &row).await?;
    }
    let sql = "UPDATE ai_settings SET mcp_enabled = $1, mcp_rows = $2, assistant_enabled = $3,
            assistant_rows = $4, provider = $5, secret = $6, revision = gen_random_uuid()
        WHERE revision = $7";
    let done = sqlx::query(sql)
        .bind(row.mcp_enabled)
        .bind(row.mcp_rows)
        .bind(row.assistant_enabled)
        .bind(row.assistant_rows)
        .bind(&row.provider)
        .bind(&row.secret)
        .bind(row.revision)
        .execute(&app.db)
        .await?;
    if done.rows_affected() == 0 {
        return Err(ApiError::Conflict(
            "someone else changed these settings at the same time; load the page again".into(),
        ));
    }
    let state = |on| if on { "on" } else { "off" };
    tracing::info!(
        "{:?} saved the AI settings: tools {}, assistant {}",
        user.username,
        state(row.mcp_enabled),
        state(row.assistant_enabled)
    );
    Ok(StatusCode::NO_CONTENT)
}

/// Asks the model for one word.
async fn try_out(app: &App, row: &Row) -> ApiResult<()> {
    let rules = Rules { system: String::new(), tools: Vec::new() };
    let mut talk = Talk::new(app, row, rules).map_err(ApiError::Invalid)?;
    let say = Say::Person("This is a test of the connection. Answer with OK.".into());
    let mut ignore = |_: &str| {};
    let why = match tokio::time::timeout(Duration::from_secs(45), talk.next(say, &mut ignore)).await
    {
        Ok(Ok(_) | Err(Halt::Refused)) => return Ok(()),
        Ok(Err(Halt::Failed(why))) => why,
        Err(_) => "there was no answer in 45 seconds".into(),
    };
    Err(ApiError::Invalid(format!("the assistant does not work with these settings: {why}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_admins_may_choose() {
        let bedrock = |region: &str, id: &str| {
            let sign_in = BedrockSignIn::AccessKey { id: id.into() };
            AiProvider::Bedrock { model: "m".into(), region: region.into(), sign_in }.checked()
        };
        assert!(bedrock(" us-east-1 ", " AKIA1 ").is_ok());
        for (region, id) in [("evil.example/", "A"), ("", "A"), ("us-east-1", ""), ("a b", "A")] {
            assert!(bedrock(region, id).is_err(), "{region} {id}");
        }
        for model in ["", "a b", "a?b", "a\nb"] {
            assert!(AiProvider::OpenAi { model: model.into() }.checked().is_err(), "{model}");
        }
        let one = bedrock("us-east-1", "A").unwrap();
        assert!(one.shares_secret(&bedrock("eu-west-1", "A").unwrap()));
        assert!(!one.shares_secret(&bedrock("us-east-1", "B").unwrap()));
        let other = AiProvider::Anthropic { model: "m".into() };
        assert!(!one.shares_secret(&other) && !other.shares_secret(&one));
    }
}
