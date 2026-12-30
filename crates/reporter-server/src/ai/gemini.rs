//! Gemini models of Google, over its Interactions API. Nothing is stored there.

use super::talk::{Call, Halt, Hear, Rules, Say, TOO_LONG, trouble, web};
use reqwest::header::{CONTENT_TYPE, HeaderValue};
use serde_json::{Value, json};

const NAME: &str = "Google";
const PLACE: &str = "https://generativelanguage.googleapis.com";

pub struct Talk {
    web: reqwest::Client,
    url: String,
    key: HeaderValue,
    /// Everything but the input.
    request: Value,
    pub said: Vec<Value>,
}

impl Talk {
    pub fn new(
        model: &str,
        secret: &str,
        rules: Rules,
        place: Option<&str>,
    ) -> Result<Self, String> {
        let mut key = HeaderValue::from_str(secret)
            .map_err(|_| "the API key has characters that cannot be sent")?;
        key.set_sensitive(true);
        let tools = rules.tools.iter().map(|t| {
            let mut parameters = t.schema();
            simplify(&mut parameters);
            json!({
                "type": "function", "name": t.name, "description": t.description,
                "parameters": parameters
            })
        });
        let tools: Vec<Value> = tools.collect();
        let mut request = json!({"model": model, "store": false});
        if !rules.system.is_empty() {
            request["system_instruction"] = rules.system.into();
        }
        if !tools.is_empty() {
            request["tools"] = tools.into();
        }
        Ok(Talk {
            web: web(place.is_none())?,
            url: format!("{}/v1beta/interactions", place.unwrap_or(PLACE)),
            key,
            request,
            said: Vec::new(),
        })
    }

    pub async fn next(&mut self, say: Say, hear: Hear<'_>) -> Result<Vec<Call>, Halt> {
        match say {
            Say::Person(text) => self.said.push(json!({"type": "user_input", "content": text})),
            Say::Answers(answers) => self.said.extend(answers.into_iter().map(|a| {
                json!({
                    "type": "function_result", "name": a.call.name, "call_id": a.call.id,
                    "result": [{"type": "text", "text": a.text}], "is_error": a.failed
                })
            })),
        }
        let mut request = self.request.clone();
        request["input"] = json!(self.said);
        let lost = |e: reqwest::Error| {
            tracing::warn!("{NAME}: {}", crate::sso::reasons(&e));
            trouble(NAME, None, None)
        };
        let answer = self
            .web
            .post(&self.url)
            .header("x-goog-api-key", self.key.clone())
            .header("api-revision", "2026-05-20")
            .header(CONTENT_TYPE, "application/json")
            .body(request.to_string())
            .send()
            .await
            .map_err(lost)?;
        let status = answer.status();
        let bytes = answer.bytes().await.map_err(lost)?;
        let answer: Value = serde_json::from_slice(&bytes).unwrap_or_default();
        if !status.is_success() {
            return Err(trouble(NAME, Some(status.as_u16()), answer["error"]["message"].as_str()));
        }
        match answer["status"].as_str() {
            Some("completed" | "requires_action") => {}
            Some("incomplete") => return Err(Halt::Failed(TOO_LONG.into())),
            other => return Err(trouble(NAME, Some(500), other)),
        }
        let steps = answer["steps"].as_array().cloned().unwrap_or_default();
        let mut calls = Vec::new();
        for step in &steps {
            let text = |name: &str| step[name].as_str().unwrap_or_default().to_owned();
            match step["type"].as_str() {
                Some("model_output") => {
                    for part in step["content"].as_array().into_iter().flatten() {
                        hear(part["text"].as_str().unwrap_or_default());
                    }
                }
                Some("function_call") => calls.push(Call {
                    id: text("id"),
                    name: text("name"),
                    arguments: step["arguments"].clone(),
                }),
                _ => {}
            }
        }
        // All of them, unchanged, because some carry a signature.
        self.said.extend(steps);
        Ok(calls)
    }
}

/// Google only knows a part of JSON Schema. The tools check their arguments anyway.
fn simplify(schema: &mut Value) {
    match schema {
        Value::Object(fields) => {
            fields.remove("additionalProperties");
            fields.values_mut().for_each(simplify);
        }
        Value::Array(items) => items.iter_mut().for_each(simplify),
        _ => {}
    }
}
