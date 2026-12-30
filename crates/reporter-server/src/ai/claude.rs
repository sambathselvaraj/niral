//! Claude, directly from Anthropic or on Amazon Bedrock.

use super::settings::{AiProvider, BedrockSignIn};
use super::talk::{Call, Halt, Hear, MAX_TOKENS, Rules, Say, TOO_LONG, builder, trouble};
use anthropic::beta::{BetaFallbackState, BetaRefusalFallbackMiddleware};
use anthropic::platforms::aws_credential_types::Credentials;
use anthropic::platforms::bedrock;
use anthropic::transport::ReqwestClient;
use anthropic::types::beta::messages::{
    BetaCacheControl, BetaContentBlock, BetaEffortLevel, BetaFallbackParam, BetaFallbacksParam,
    BetaMessage, BetaMessageParam, BetaOutputConfig, BetaStopReason, BetaTextBlockParam,
    BetaThinkingConfigAdaptive, BetaTool, BetaToolInputSchema, MessageCreateParams,
};
use anthropic::{CallError, StreamError};
use serde_json::{Value, json};

enum Client {
    Anthropic(anthropic::Client),
    Bedrock(bedrock::Client),
}

pub struct Talk {
    client: Client,
    name: &'static str,
    /// Everything but the messages.
    params: MessageCreateParams,
    /// Which model answers after one refused.
    fallback: BetaFallbackState,
    pub said: Vec<BetaMessageParam>,
}

/// Models that can refuse, and for which Anthropic then finds another one.
fn has_fallback(model: &str) -> bool {
    ["opus-5", "sonnet-5-5", "sonnet-5-6", "fable-5"].iter().any(|m| model.contains(m))
}

/// Models that do not decide themselves how much to think.
fn is_older(model: &str) -> bool {
    ["claude-3", "-4-5", "-4-1", "-4-0", "-4-2025"].iter().any(|m| model.contains(m))
}

/// A model that takes over on Bedrock, in the same region.
fn bedrock_fallback(model: &str) -> Option<String> {
    let (region, name) = model.split_once("anthropic.")?;
    let plain = region.is_empty() || region.ends_with('.');
    (plain && has_fallback(name)).then(|| format!("{region}anthropic.claude-opus-4-8"))
}

impl Talk {
    pub fn new(
        provider: &AiProvider,
        secret: String,
        rules: Rules,
        place: Option<&str>,
    ) -> Result<Self, String> {
        let web = ReqwestClient::from_builder(builder()?).map_err(|e| e.to_string())?;
        let (client, model) = match provider {
            AiProvider::Bedrock { model, region, sign_in } => {
                let auth = match sign_in {
                    BedrockSignIn::ApiKey => bedrock::Auth::ApiKey(secret),
                    BedrockSignIn::AccessKey { id } => {
                        Credentials::new(id, secret, None, None, "niral").into()
                    }
                    BedrockSignIn::Server => bedrock::Auth::Default,
                };
                let mut client = bedrock::ClientBuilder::new()
                    .region(region.as_str())
                    .auth(auth)
                    .http_client(web);
                if let Some(model) = bedrock_fallback(model) {
                    let next = [BetaFallbackParam::new(model)];
                    client = client.middleware(BetaRefusalFallbackMiddleware::new(next));
                }
                if let Some(place) = place {
                    client = client.base_url(place);
                }
                (Client::Bedrock(client.build().map_err(|e| e.to_string())?), model)
            }
            AiProvider::Anthropic { model } => {
                let mut client = anthropic::Client::builder().api_key(secret).http_client(web);
                if let Some(place) = place {
                    client = client.base_url(place);
                }
                (Client::Anthropic(client.build().map_err(|e| e.to_string())?), model)
            }
            _ => return Err("this is not a provider of Claude".into()),
        };

        let mut params = MessageCreateParams::new(model.as_str(), [], MAX_TOKENS);
        if !rules.system.is_empty() {
            let system = BetaTextBlockParam::new(rules.system);
            params = params.system([system.cache_control(BetaCacheControl::ephemeral())]);
        }
        for tool in rules.tools {
            let schema = BetaToolInputSchema::try_from(tool.schema()).map_err(|e| e.to_string())?;
            let mut tool =
                BetaTool::new(tool.name, schema).description(tool.description.to_owned());
            if !is_older(model) {
                tool = tool.eager_input_streaming(true);
            }
            params = params.add_tool(tool);
        }
        if !is_older(model) {
            // The conversation so far is kept ready as well.
            params = params
                .cache_control(BetaCacheControl::ephemeral())
                .thinking(BetaThinkingConfigAdaptive::new())
                .output_config(BetaOutputConfig::new().effort(BetaEffortLevel::Medium));
        }
        let name = match client {
            Client::Anthropic(_) => "Anthropic",
            Client::Bedrock(_) => "Amazon Bedrock",
        };
        if matches!(client, Client::Anthropic(_)) && has_fallback(model) {
            params = params
                .add_beta("server-side-fallback-2026-07-01")
                .fallbacks(BetaFallbacksParam::Default);
        }
        Ok(Talk { client, name, params, fallback: BetaFallbackState::new(), said: Vec::new() })
    }

    pub async fn next(&mut self, say: Say, hear: Hear<'_>) -> Result<Vec<Call>, Halt> {
        self.said.push(message(say)?);
        let params = self.params.clone().messages(self.said.clone());
        let call = match &self.client {
            Client::Anthropic(client) => client.beta().messages().create_stream(params),
            Client::Bedrock(client) => {
                let call = client.beta().messages().create_stream(params);
                call.extension(self.fallback.clone())
            }
        };
        let mut stream = call.accumulate().await.map_err(|e| self.call_failed(&e))?;
        while let Some(event) = stream.try_next().await.map_err(|e| self.stream_failed(&e))? {
            if let Some(text) = event.text_delta() {
                hear(text);
            }
        }
        let reply = stream.final_message().await.map_err(|e| self.stream_failed(&e))?;
        let calls = match reply.stop_reason {
            Some(BetaStopReason::EndTurn | BetaStopReason::StopSequence) => Vec::new(),
            // A reply that stopped for another reason can hold half a call.
            Some(BetaStopReason::ToolUse) => reply
                .tool_uses()
                .map(|call| Call {
                    id: call.id.clone(),
                    name: call.name.clone(),
                    arguments: serde_json::to_value(&call.input).unwrap_or_default(),
                })
                .collect(),
            Some(BetaStopReason::Refusal) => return Err(Halt::Refused),
            Some(BetaStopReason::MaxTokens) => return Err(Halt::Failed(TOO_LONG.into())),
            other => {
                tracing::warn!("{} stopped with {other:?}", self.name);
                return Err(Halt::Failed("the model stopped too early; try again".into()));
            }
        };
        self.said.push(kept(reply).into());
        Ok(calls)
    }

    fn call_failed(&self, error: &CallError) -> Halt {
        match error {
            CallError::Api(e) => trouble(self.name, Some(e.status().as_u16()), e.message()),
            other => self.lost(other),
        }
    }

    fn stream_failed(&self, error: &StreamError) -> Halt {
        match error {
            // Only happens to requests that were fine, when there is too much to do.
            StreamError::Event(e) => trouble(self.name, Some(500), e.message()),
            other => self.lost(other),
        }
    }

    fn lost(&self, error: &dyn std::error::Error) -> Halt {
        tracing::warn!("{}: {}", self.name, crate::sso::reasons(error));
        trouble(self.name, None, None)
    }
}

/// What has to be sent back of a reply. After a refusal another model answers in the same
/// reply, and the thoughts and calls of the first one must go.
fn kept(mut reply: BetaMessage) -> BetaMessage {
    let blocks = &reply.content;
    let last = blocks.iter().rposition(|b| b.kind() == "fallback").unwrap_or(0);
    let mut at = 0;
    reply.content.retain(|block| {
        at += 1;
        match block {
            BetaContentBlock::Text(text) => !text.text.is_empty(),
            BetaContentBlock::Thinking(_)
            | BetaContentBlock::RedactedThinking(_)
            | BetaContentBlock::ToolUse(_) => at > last,
            _ => true,
        }
    });
    reply
}

fn message(say: Say) -> Result<BetaMessageParam, Halt> {
    let content: Vec<Value> = match say {
        Say::Person(text) => vec![json!({"type": "text", "text": text})],
        Say::Answers(answers) => answers
            .into_iter()
            .map(|a| {
                json!({
                    "type": "tool_result", "tool_use_id": a.call.id, "content": a.text,
                    "is_error": a.failed
                })
            })
            .collect(),
    };
    BetaMessageParam::try_from(json!({"role": "user", "content": content}))
        .map_err(|e| Halt::Failed(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_answers_after_a_refusal() {
        for (model, next) in [
            ("global.anthropic.claude-opus-5-6", Some("global.anthropic.claude-opus-4-8")),
            ("us.anthropic.claude-sonnet-5-5", Some("us.anthropic.claude-opus-4-8")),
            ("anthropic.claude-opus-5", Some("anthropic.claude-opus-4-8")),
            ("global.anthropic.claude-haiku-5-5", None),
            ("arn:aws:bedrock:us-east-1:1:application-inference-profile/x", None),
        ] {
            assert_eq!(bedrock_fallback(model).as_deref(), next, "{model}");
        }
        assert!(has_fallback("claude-opus-5-6") && !has_fallback("claude-opus-4-8"));
        assert!(is_older("claude-haiku-4-5") && !is_older("claude-haiku-5-5"));
    }
}
