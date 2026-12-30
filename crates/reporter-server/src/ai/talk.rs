//! A conversation with a model, whoever runs it.

use super::settings::{AiProvider, Row};
use super::tools::Tool;
use super::{claude, claude_code, gemini, openai};
use crate::App;
use serde_json::Value;

/// What the model wants done.
#[derive(Debug)]
pub struct Call {
    pub id: String,
    pub name: String,
    /// As the model wrote them, which can be anything.
    pub arguments: Value,
}

pub struct Answer {
    pub call: Call,
    pub text: String,
    pub failed: bool,
}

pub enum Say {
    Person(String),
    Answers(Vec<Answer>),
}

#[derive(Debug, PartialEq)]
pub enum Halt {
    /// The model does not want to do this.
    Refused,
    /// In words for the person.
    Failed(String),
}

impl From<String> for Halt {
    fn from(why: String) -> Self {
        Halt::Failed(why)
    }
}

/// Gets the text of the model as it is written.
pub type Hear<'a> = &'a mut (dyn FnMut(&str) + Send);

/// What stays the same for a whole conversation, so that the provider can keep it ready.
pub struct Rules {
    pub system: String,
    pub tools: Vec<Tool>,
}

/// Enough for a large report in one go.
pub const MAX_TOKENS: i64 = 64_000;

/// Keeps what was said in the form of its provider, because models need their own words back
/// unchanged.
pub enum Talk {
    Claude(Box<claude::Talk>),
    OpenAi(openai::Talk),
    Gemini(gemini::Talk),
    ClaudeCode(Box<claude_code::Talk>),
}

impl Talk {
    pub fn new(app: &App, row: &Row, rules: Rules) -> Result<Self, String> {
        let provider = row.provider.as_ref().ok_or("no provider is chosen")?;
        let secret = row.open(app)?;
        let place = app.config.ai_test_url.as_deref();
        Ok(match &provider.0 {
            AiProvider::Anthropic { .. } | AiProvider::Bedrock { .. } => {
                Talk::Claude(Box::new(claude::Talk::new(&provider.0, secret, rules, place)?))
            }
            AiProvider::OpenAi { model } => {
                Talk::OpenAi(openai::Talk::new(model, &secret, rules, place)?)
            }
            AiProvider::Gemini { model } => {
                Talk::Gemini(gemini::Talk::new(model, &secret, rules, place)?)
            }
            AiProvider::ClaudeCode { model, .. } => {
                let program = app.config.claude_code.clone();
                let program = program.ok_or("REPORTER_CLAUDE_CODE is not set on the server")?;
                let folder = app.config.data_dir.join("claude-code");
                Talk::ClaudeCode(Box::new(claude_code::Talk::new(program, folder, model, rules)))
            }
        })
    }

    /// Says something and returns what the model wants done. Nothing means that it is finished.
    /// If this fails, the conversation has to be taken back with `forget`.
    pub async fn next(&mut self, say: Say, hear: Hear<'_>) -> Result<Vec<Call>, Halt> {
        match self {
            Talk::Claude(talk) => talk.next(say, hear).await,
            Talk::OpenAi(talk) => talk.next(say, hear).await,
            Talk::Gemini(talk) => talk.next(say, hear).await,
            Talk::ClaudeCode(talk) => talk.next(say, hear).await,
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Talk::Claude(talk) => talk.said.len(),
            Talk::OpenAi(talk) => talk.said.len(),
            Talk::Gemini(talk) => talk.said.len(),
            Talk::ClaudeCode(talk) => talk.said.len(),
        }
    }

    /// Takes back everything after the first `len` messages.
    pub fn forget(&mut self, len: usize) {
        match self {
            Talk::Claude(talk) => talk.said.truncate(len),
            Talk::OpenAi(talk) => talk.said.truncate(len),
            Talk::Gemini(talk) => talk.said.truncate(len),
            Talk::ClaudeCode(talk) => talk.forget(len),
        }
    }
}

pub const TOO_LONG: &str = "the answer became too long; ask for less at once";

/// What a person is told when a provider answers with an error.
pub fn trouble(provider: &str, status: Option<u16>, message: Option<&str>) -> Halt {
    let message = message.unwrap_or_default();
    tracing::warn!("{provider} answered with an error: {status:?} {message}");
    Halt::Failed(match status {
        // Providers repeat a part of the key here.
        Some(401 | 403) => format!(
            "{provider} did not accept the credentials, or they may not use this model; an admin \
             can change them"
        ),
        Some(402) => format!("the account at {provider} has no credit left"),
        Some(404) => format!("{provider} does not know the model; an admin can change it"),
        Some(429) => format!("{provider} is limiting the use of this account; try again later"),
        Some(500..) => format!("{provider} has a problem at the moment; try again later"),
        Some(_) if !message.is_empty() => {
            let short: String = message.chars().take(300).collect();
            format!("{provider} refused the request: {short}")
        }
        _ => format!("the connection to {provider} was lost; try again"),
    })
}

/// A web client for the providers without a library of their own.
pub fn web(https_only: bool) -> Result<reqwest::Client, String> {
    builder()?
        .https_only(https_only)
        .read_timeout(std::time::Duration::from_secs(600))
        .build()
        .map_err(|e| e.to_string())
}

pub fn builder() -> Result<reqwest::ClientBuilder, String> {
    Ok(reqwest::Client::builder()
        .tls_backend_preconfigured(crate::sso::tls(None)?)
        // A redirect could take the key somewhere else.
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(std::time::Duration::from_secs(15)))
}
