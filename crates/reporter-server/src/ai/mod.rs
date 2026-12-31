//! AI: tools such as Claude Code that connect to this server, and the assistant in the designer.

pub mod access;
pub mod assistant;
mod claude;
mod claude_code;
mod gemini;
pub mod mcp;
pub mod oauth;
mod openai;
pub mod settings;
mod source;
pub mod talk;
mod tools;

use crate::App;
use crate::auth::{Role, User};
use crate::error::ApiResult;
use axum::Json;
use axum::extract::State;
use serde::Serialize;
use settings::Row;
use std::sync::Arc;

/// Where AI tools connect to.
pub fn address(app: &App) -> String {
    format!("{}/mcp", app.config.public_url)
}

/// Whose model the assistant uses, so that people know where their work goes.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize)]
pub struct AiAssistant {
    provider: &'static str,
    model: String,
    /// It also gets rows of data.
    rows: bool,
}

/// What is turned on for the person who asks.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize)]
pub struct AiInfo {
    /// The address for AI tools.
    mcp: Option<String>,
    assistant: Option<AiAssistant>,
}

pub async fn info(State(app): State<Arc<App>>, user: User) -> ApiResult<Json<AiInfo>> {
    if user.role == Role::Viewer {
        return Ok(Json(AiInfo { mcp: None, assistant: None }));
    }
    let row = Row::load(&app).await?;
    let provider = row.provider.filter(|p| row.assistant_enabled && p.is_for(user.id));
    let assistant = provider.map(|p| AiAssistant {
        provider: p.name(),
        model: p.model().to_owned(),
        rows: row.assistant_rows,
    });
    Ok(Json(AiInfo { mcp: row.mcp_enabled.then(|| address(&app)), assistant }))
}
