//! Models of OpenAI, over its Responses API. Nothing is stored there.

use super::talk::{Call, Halt, Hear, Rules, Say, TOO_LONG, trouble, web};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use serde_json::{Value, json};

const NAME: &str = "OpenAI";
const PLACE: &str = "https://api.openai.com";
const LONGEST: usize = 20_000_000;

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
        let mut key = HeaderValue::from_str(&format!("Bearer {secret}"))
            .map_err(|_| "the API key has characters that cannot be sent")?;
        key.set_sensitive(true);
        let tools = rules.tools.iter().map(|t| {
            json!({
                "type": "function", "name": t.name, "description": t.description,
                "parameters": t.schema(), "strict": false
            })
        });
        Ok(Talk {
            web: web(place.is_none())?,
            url: format!("{}/v1/responses", place.unwrap_or(PLACE)),
            key,
            request: json!({
                "model": model, "instructions": rules.system, "tools": tools.collect::<Vec<_>>(),
                "store": false, "stream": true, "include": ["reasoning.encrypted_content"]
            }),
            said: Vec::new(),
        })
    }

    pub async fn next(&mut self, say: Say, hear: Hear<'_>) -> Result<Vec<Call>, Halt> {
        match say {
            Say::Person(text) => self.said.push(json!({"role": "user", "content": text})),
            Say::Answers(answers) => self.said.extend(answers.into_iter().map(
                |a| json!({"type": "function_call_output", "call_id": a.call.id, "output": a.text}),
            )),
        }
        let mut request = self.request.clone();
        request["input"] = json!(self.said);
        let lost = |e: reqwest::Error| {
            tracing::warn!("{NAME}: {}", crate::sso::reasons(&e));
            trouble(NAME, None, None)
        };
        let mut answer = self
            .web
            .post(&self.url)
            .header(AUTHORIZATION, self.key.clone())
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "text/event-stream")
            .body(request.to_string())
            .send()
            .await
            .map_err(lost)?;
        if !answer.status().is_success() {
            let status = answer.status().as_u16();
            let body: Value =
                serde_json::from_slice(&answer.bytes().await.map_err(lost)?).unwrap_or_default();
            return Err(trouble(NAME, Some(status), body["error"]["message"].as_str()));
        }

        let mut waiting = Vec::new();
        let mut total = 0;
        while let Some(chunk) = answer.chunk().await.map_err(lost)? {
            total += chunk.len();
            if total > LONGEST {
                return Err(Halt::Failed(TOO_LONG.into()));
            }
            waiting.extend_from_slice(&chunk);
            while let Some(end) = waiting.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = waiting.drain(..=end).collect();
                // The type is also inside the data, which is always a single line.
                let Some(data) = line.strip_prefix(b"data:") else { continue };
                let Ok(event) = serde_json::from_slice::<Value>(data) else { continue };
                match event["type"].as_str().unwrap_or_default() {
                    "response.output_text.delta" | "response.refusal.delta" => {
                        hear(event["delta"].as_str().unwrap_or_default());
                    }
                    "response.completed" => return self.finished(&event["response"]),
                    "response.incomplete" => {
                        let why = event["response"]["incomplete_details"]["reason"].as_str();
                        return Err(match why {
                            Some("content_filter") => Halt::Refused,
                            _ => Halt::Failed(TOO_LONG.into()),
                        });
                    }
                    "response.failed" => {
                        let message = event["response"]["error"]["message"].as_str();
                        return Err(trouble(NAME, Some(500), message));
                    }
                    "error" => return Err(trouble(NAME, Some(500), event["message"].as_str())),
                    _ => {}
                }
            }
        }
        Err(trouble(NAME, None, None))
    }

    fn finished(&mut self, response: &Value) -> Result<Vec<Call>, Halt> {
        let output = response["output"].as_array().cloned().unwrap_or_default();
        let text = |item: &Value, name: &str| item[name].as_str().unwrap_or_default().to_owned();
        let calls = output.iter().filter(|item| item["type"] == "function_call").map(|item| {
            let written = text(item, "arguments");
            Call {
                id: text(item, "call_id"),
                name: text(item, "name"),
                arguments: serde_json::from_str(&written).unwrap_or(Value::String(written)),
            }
        });
        let calls = calls.collect();
        self.said.extend(output);
        Ok(calls)
    }
}
