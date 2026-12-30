//! The assistant in the designer, with a stand-in for the providers of models.

mod common;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use common::*;
use reporter_server::auth::Role;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What the model does next.
#[derive(Clone)]
enum Act {
    Say(&'static str),
    Use(&'static str, Value),
    Refuse,
    CutOff,
    Fail(u16),
    Wait,
}

struct Request {
    path: String,
    headers: HeaderMap,
    body: Value,
}

#[derive(Default)]
struct Model {
    acts: Mutex<VecDeque<Act>>,
    requests: Mutex<Vec<Request>>,
}

impl Model {
    async fn start() -> (Arc<Self>, String) {
        let model = Arc::new(Model::default());
        let router = Router::new().fallback(reply).with_state(model.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (model, url)
    }

    fn will(&self, acts: impl IntoIterator<Item = Act>) {
        self.acts.lock().unwrap().extend(acts);
    }

    fn requests(&self) -> Vec<Request> {
        std::mem::take(&mut self.requests.lock().unwrap())
    }
}

async fn reply(
    State(model): State<Arc<Model>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path().to_owned();
    let body = serde_json::from_slice(&body).unwrap();
    model.requests.lock().unwrap().push(Request { path: path.clone(), headers, body });
    let act = model.acts.lock().unwrap().pop_front().expect("one request too many");
    if let Act::Wait = act {
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
    if let Act::Fail(status) = act {
        let error = json!({"type": "error", "error": {"type": "x", "message": "sk-secret is bad"}});
        return (StatusCode::from_u16(status).unwrap(), axum::Json(error)).into_response();
    }
    let sse = |events: Vec<Value>| {
        let lines =
            events.iter().map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()));
        ([("content-type", "text/event-stream")], lines.collect::<String>()).into_response()
    };
    match path.as_str() {
        "/v1/messages" => sse(claude(&act)),
        "/v1/responses" => sse(openai(&act)),
        "/v1beta/interactions" => axum::Json(gemini(&act)).into_response(),
        _ if path.ends_with("/invoke-with-response-stream") => {
            let frames = claude(&act).iter().flat_map(frame).collect::<Vec<u8>>();
            ([("content-type", "application/vnd.amazon.eventstream")], frames).into_response()
        }
        other => panic!("{other}"),
    }
}

fn claude(act: &Act) -> Vec<Value> {
    let thought = json!({"type": "thinking", "thinking": "", "signature": "signed"});
    let mut events = vec![
        json!({"type": "message_start", "message": {
            "id": "msg_1", "type": "message", "role": "assistant", "model": "claude", "content": [],
            "stop_reason": null, "stop_sequence": null, "usage": {"input_tokens": 1, "output_tokens": 1}}}),
        json!({"type": "content_block_start", "index": 0, "content_block": thought}),
        json!({"type": "content_block_stop", "index": 0}),
    ];
    if let Act::Refuse = act {
        events.truncate(1);
        events.extend([
            json!({"type": "message_delta", "usage": {"output_tokens": 0},
                "delta": {"stop_reason": "refusal", "stop_sequence": null}}),
            json!({"type": "message_stop"}),
        ]);
        return events;
    }
    let (block, delta, stop) = match act {
        Act::Say(text) => (
            json!({"type": "text", "text": ""}),
            json!({"type": "text_delta", "text": text}),
            "end_turn",
        ),
        Act::Use(name, input) => (
            json!({"type": "tool_use", "id": "toolu_1", "name": name, "input": {}}),
            json!({"type": "input_json_delta", "partial_json": input.to_string()}),
            "tool_use",
        ),
        _ => (
            json!({"type": "tool_use", "id": "toolu_1", "name": "write_report", "input": {}}),
            json!({"type": "input_json_delta", "partial_json": "{\"content\": \"half"}),
            "max_tokens",
        ),
    };
    events.extend([
        json!({"type": "content_block_start", "index": 1, "content_block": block}),
        json!({"type": "content_block_delta", "index": 1, "delta": delta}),
        json!({"type": "content_block_stop", "index": 1}),
        json!({"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": null},
            "usage": {"output_tokens": 5}}),
        json!({"type": "message_stop"}),
    ]);
    events
}

fn frame(event: &Value) -> Vec<u8> {
    use aws_smithy_types::event_stream::{Header, HeaderValue, Message};
    let bytes = base64::engine::general_purpose::STANDARD.encode(event.to_string());
    let mut message = Message::new(json!({"bytes": bytes}).to_string().into_bytes());
    for (name, value) in [
        (":event-type", "chunk"),
        (":content-type", "application/json"),
        (":message-type", "event"),
    ] {
        message = message.add_header(Header::new(name, HeaderValue::String(value.into())));
    }
    let mut frame = Vec::new();
    aws_smithy_eventstream::frame::write_message_to(&message, &mut frame).unwrap();
    frame
}

fn openai(act: &Act) -> Vec<Value> {
    let thought =
        json!({"type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "x"});
    let finished = |item: Value| json!({"type": "response.completed", "response": {"output": [thought, item]}});
    match act {
        Act::Say(text) => vec![
            json!({"type": "response.output_text.delta", "delta": text}),
            finished(json!({"type": "message", "role": "assistant", "id": "msg_1",
                "content": [{"type": "output_text", "text": text}]})),
        ],
        Act::Use(name, input) => vec![finished(json!({"type": "function_call", "id": "fc_1",
            "call_id": "call_1", "name": name, "arguments": input.to_string()}))],
        Act::Refuse => vec![json!({"type": "response.incomplete",
            "response": {"incomplete_details": {"reason": "content_filter"}}})],
        _ => vec![json!({"type": "response.incomplete",
            "response": {"incomplete_details": {"reason": "max_output_tokens"}}})],
    }
}

fn gemini(act: &Act) -> Value {
    let thought = json!({"type": "thought", "signature": "signed"});
    match act {
        Act::Say(text) => json!({"id": "1", "status": "completed", "steps": [thought,
            {"type": "model_output", "content": [{"type": "text", "text": text}]}]}),
        Act::Use(name, input) => json!({"id": "1", "status": "requires_action", "steps": [thought,
            {"type": "function_call", "id": "call_1", "name": name, "arguments": input}]}),
        _ => json!({"id": "1", "status": "incomplete", "steps": []}),
    }
}

async fn setup(name: &str) -> (Server, Arc<Model>, Client) {
    let (model, url) = Model::start().await;
    let server = Server::with(name, |config| config.ai_test_url = Some(url)).await;
    let admin = server.user("admin", Role::Admin, true).await;
    (server, model, admin)
}

/// Saves the settings with some changes, like the page does.
async fn configure(admin: &Client, change: Value) -> Reply {
    let mut form = admin.get("/ai/settings").await.ok();
    for (name, value) in change.as_object().unwrap() {
        form[name] = value.clone();
    }
    admin.put("/ai/settings", form).await
}

async fn turn_on(admin: &Client, model: &Model, provider: Value, rows: bool) {
    model.will([Act::Say("OK")]);
    let form = json!({"assistant_enabled": true, "assistant_rows": rows, "provider": provider,
        "secret": "sk-secret"});
    assert_eq!(configure(admin, form).await.status, StatusCode::NO_CONTENT);
    model.requests();
}

fn anthropic() -> Value {
    json!({"provider": "anthropic", "model": "claude-opus-5-6"})
}

fn sales() -> Value {
    let columns =
        json!([{"name": "customer", "type": "text"}, {"name": "amount", "type": "decimal"}]);
    let rows = json!([["Anna", 12.5], ["Ben", 40]]);
    let source = json!({"type": "manual", "columns": columns, "rows": rows});
    report("Draft", json!([{"name": "Sales", "source": source}]))
}

struct Said {
    events: Vec<Value>,
}

impl Said {
    fn of(&self, kind: &str) -> Vec<&Value> {
        self.events.iter().filter(|e| e["event"] == kind).collect()
    }

    fn chat(&self) -> Value {
        self.events[0]["chat"].clone()
    }

    fn text(&self) -> String {
        self.of("text").iter().map(|e| text(&e["text"])).collect()
    }

    #[track_caller]
    fn failed(&self, why: &str) {
        let last = self.events.last().unwrap();
        assert!(last["event"] == "failed" && text(&last["why"]).contains(why), "{last}");
    }
}

async fn ask(person: &Client, folder: &str, chat: &Value, report: &Value, text: &str) -> Said {
    let form = json!({"chat": chat, "folder_id": folder, "definition": report, "text": text});
    let reply = person.post("/ai/chat", form).await;
    let body = String::from_utf8_lossy(&reply.bytes).into_owned();
    assert_eq!(reply.status, StatusCode::OK, "{body}");
    let events = body.lines().filter(|l| !l.is_empty()).map(|l| serde_json::from_str(l).unwrap());
    Said { events: events.collect() }
}

fn title(text: &str) -> Value {
    json!({"edits": [{"old_text": "\"Hello\"", "new_text": format!("{text:?}")}]})
}

#[tokio::test]
async fn it_changes_the_report_on_the_screen() {
    let (server, model, admin) = setup("assistant_edit").await;
    let home = folder(&admin, "Home", &[]).await;
    turn_on(&admin, &model, anthropic(), true).await;
    let info = admin.get("/ai").await.ok();
    let wanted = json!({"provider": "Anthropic", "model": "claude-opus-5-6", "rows": true});
    assert_eq!(info["assistant"], wanted);

    model.will([
        Act::Use("get_sample_data", json!({"dataset": "Sales"})),
        Act::Use("edit_report", title("Sales")),
        Act::Use("preview_report", json!({})),
        Act::Say("The title is changed."),
    ]);
    let said = ask(&admin, &home, &Value::Null, &sales(), "Change the title").await;
    assert_eq!(said.events[0]["fresh"], true);
    assert_eq!(said.text(), "The title is changed.");
    assert_eq!(said.of("tool").len(), 3);
    assert_eq!(said.of("report").len(), 1);
    assert_eq!(said.events.last().unwrap()["event"], "done");
    let changed = said.of("report")[0]["report"].clone();
    assert!(changed.to_string().contains("\"text\":\"Sales\""), "{changed}");
    let requests = model.requests();
    let answers: Vec<String> = requests
        .iter()
        .map(|r| r.body["messages"].as_array().unwrap().last().unwrap().to_string())
        .collect();
    assert!(answers[0].contains("Change the title") && answers[0].contains("<report>"));
    assert!(answers[1].contains("Anna"), "{}", answers[1]);
    assert!(answers[2].contains("No problems were found"), "{}", answers[2]);
    assert!(answers[3].contains("Page 1 of 1"), "{}", answers[3]);

    // What the model needs to go on, and to be quick: everything before stays the same.
    let last = &requests[3];
    assert_eq!(last.headers["authorization"], "Bearer sk-secret");
    assert_eq!(last.body["thinking"]["type"], "adaptive");
    assert_eq!(last.body["output_config"]["effort"], "medium");
    assert_eq!(last.body["fallbacks"], "default");
    assert_eq!(last.body["tools"][0]["eager_input_streaming"], true);
    assert_eq!(last.body["messages"][1]["content"][0]["signature"], "signed");
    for pair in requests.windows(2) {
        assert_eq!(pair[0].body["system"], pair[1].body["system"]);
        assert_eq!(pair[0].body["tools"], pair[1].body["tools"]);
        let (before, after) = (&pair[0].body["messages"], &pair[1].body["messages"]);
        let before = before.as_array().unwrap();
        assert_eq!(before[..], after.as_array().unwrap()[..before.len()]);
    }

    // The report is only sent again if the person changed it, for example by going back.
    let chat = said.chat();
    model.will([Act::Say("Yes."), Act::Say("I see.")]);
    let said = ask(&admin, &home, &chat, &changed, "Are you sure?").await;
    assert_eq!((said.events[0]["fresh"].clone(), said.chat()), (json!(false), chat.clone()));
    ask(&admin, &home, &chat, &sales(), "I went back").await;
    let requests = model.requests();
    let last = |r: &Request| r.body["messages"].as_array().unwrap().last().unwrap().to_string();
    assert!(!last(&requests[0]).contains("<report>"));
    assert!(last(&requests[1]).contains("The report was changed"), "{}", last(&requests[1]));
    // Nothing is saved.
    assert_eq!(admin.get(&format!("/folders/{home}")).await.ok()["reports"], json!([]));
    drop(server);
}

#[tokio::test]
async fn answers_that_are_cut_short() {
    let (server, model, admin) = setup("assistant_cut").await;
    let home = folder(&admin, "Home", &[]).await;
    turn_on(&admin, &model, anthropic(), true).await;
    let report = sales();

    model.will([Act::Use("edit_report", title("Sales")), Act::CutOff]);
    let said = ask(&admin, &home, &Value::Null, &report, "First wish").await;
    said.failed("too long");
    // What was done until then stays, for the person to keep or undo.
    assert_eq!(said.of("report").len(), 1);
    let chat = said.chat();
    model.requests();
    model.will([Act::Say("Fine.")]);
    ask(&admin, &home, &chat, &report, "Go on").await;
    let request = model.requests().remove(0);
    let messages = request.body["messages"].as_array().unwrap().clone();
    assert_eq!(messages.len(), 1);
    assert!(messages[0].to_string().contains("First wish"), "{}", messages[0]);

    model.will([Act::Refuse]);
    ask(&admin, &home, &chat, &report, "Something bad").await.failed("did not want");
    model.will([Act::Fail(400)]);
    ask(&admin, &home, &chat, &report, "x").await.failed("refused the request");
    model.will([Act::Fail(401)]);
    let said = ask(&admin, &home, &chat, &report, "x").await;
    said.failed("did not accept the credentials");
    assert!(!said.events.last().unwrap().to_string().contains("sk-secret"));
    // Bad arguments and unknown tools go back to the model.
    model.requests();
    model.will([
        Act::Use("edit_report", json!({"edits": 1})),
        Act::Use("delete_report", json!({})),
        Act::Use("write_report", json!({"format": "definition", "content": "{"})),
        Act::Say("Sorry."),
    ]);
    ask(&admin, &home, &chat, &report, "x").await;
    for request in &model.requests()[1..] {
        let last = request.body["messages"].as_array().unwrap().last().unwrap();
        assert_eq!(last["content"][0]["is_error"], true, "{last}");
    }
    // It does not go on forever.
    model.will(std::iter::repeat_n(Act::Use("read_report", json!({})), 40));
    ask(&admin, &home, &chat, &report, "x").await.failed("too many steps");

    // When the person goes away it stops, and is ready for the next message.
    model.requests();
    model.will([Act::Wait]);
    let form = json!({"chat": chat, "folder_id": home, "definition": report, "text": "Slow"});
    let waiting =
        tokio::time::timeout(Duration::from_millis(700), admin.post("/ai/chat", form.clone()));
    let (gone, second) = tokio::join!(waiting, async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        admin.post("/ai/chat", form.clone()).await
    });
    assert!(gone.is_err());
    second.refused(StatusCode::TOO_MANY_REQUESTS, "still working");
    tokio::time::sleep(Duration::from_millis(100)).await;
    model.will([Act::Say("Here.")]);
    let said = ask(&admin, &home, &chat, &report, "Again").await;
    assert_eq!((said.text(), said.events[0]["fresh"].clone()), ("Here.".into(), json!(false)));
    drop(server);
}

#[tokio::test]
async fn who_may_use_it_and_for_what() {
    let (server, model, admin) = setup("assistant_access").await;
    let designer = server.user("dora", Role::Designer, false).await;
    let viewer = server.user("vic", Role::Viewer, false).await;
    let home = folder(&admin, "Home", &[(&designer, "edit"), (&viewer, "view")]).await;
    let other = folder(&admin, "Other", &[]).await;
    let form = |folder: &str| json!({"folder_id": folder, "definition": sales(), "text": "Hello"});
    let off = designer.post("/ai/chat", form(&home)).await;
    off.refused(StatusCode::UNPROCESSABLE_ENTITY, "turned the assistant off");
    turn_on(&admin, &model, anthropic(), false).await;
    viewer.post("/ai/chat", form(&home)).await.refused(StatusCode::FORBIDDEN, "viewers");
    assert_eq!(viewer.get("/ai").await.ok()["assistant"], Value::Null);
    let foreign = designer.post("/ai/chat", form(&other)).await;
    assert_eq!(foreign.status, StatusCode::NOT_FOUND);
    let mut empty = form(&home);
    empty["text"] = " ".into();
    assert_eq!(designer.post("/ai/chat", empty).await.status, StatusCode::UNPROCESSABLE_ENTITY);

    // It can do no more than the person, and sees no data unless an admin allows it.
    let id = connection(&admin, &[]).await;
    let sql =
        json!({"edits": [{"old_text": "\"type\": \"manual\"", "new_text": "\"type\": \"query\""}]});
    let source = json!({"type": "query", "connection": id, "sql": "SELECT 1 AS n"});
    let query = report("Q", json!([{"name": "Q", "source": source}])).to_string();
    model.will([
        Act::Use("get_sample_data", json!({"dataset": "Sales"})),
        Act::Use("preview_report", json!({})),
        Act::Use("list_tables", json!({"connection_id": id})),
        Act::Use("write_report", json!({"format": "script", "content": "fn layout(r, p, d) {}"})),
        Act::Use("write_report", json!({"format": "definition", "content": query})),
        Act::Use("edit_report", sql),
        Act::Say("No."),
    ]);
    let said = ask(&designer, &home, &Value::Null, &sales(), "Try").await;
    assert_eq!(said.of("report").len(), 0);
    let requests = model.requests();
    let last = |at: usize| {
        let messages = requests[at].body["messages"].as_array().unwrap();
        messages.last().unwrap()["content"][0].clone()
    };
    assert!(!last(1).to_string().contains("Anna") && last(1).to_string().contains("customer"));
    assert!(last(2).to_string().contains("has not allowed"), "{}", last(2));
    for at in 3..=6 {
        assert_eq!(last(at)["is_error"], true, "{at}: {}", last(at));
    }
    assert!(last(4).to_string().contains("may not add or change scripts"), "{}", last(4));
    assert!(requests[0].body["system"].to_string().contains("may not write SQL"));

    // Someone else's conversation, or one from before the settings changed, starts again.
    let chat = said.chat();
    model.will([Act::Say("Hi."), Act::Say("Hi."), Act::Say("Hi.")]);
    let theirs = ask(&admin, &home, &chat, &sales(), "Hello").await;
    assert!(theirs.events[0]["fresh"] == true && theirs.chat() != chat);
    assert_eq!(ask(&designer, &home, &chat, &sales(), "Hello").await.events[0]["fresh"], false);
    configure(&admin, json!({"assistant_rows": true})).await.ok();
    assert_eq!(ask(&designer, &home, &chat, &sales(), "Hello").await.events[0]["fresh"], true);
}

#[tokio::test]
async fn every_provider() {
    let (server, model, admin) = setup("assistant_providers").await;
    let home = folder(&admin, "Home", &[]).await;
    let bedrock = |sign_in: Value| {
        json!({"provider": "bedrock", "model": "eu.anthropic.claude-opus-5-6", "region": "eu-west-1",
            "sign_in": sign_in})
    };
    let access_key = json!({"how": "access_key", "id": "AKIDEXAMPLE"});
    for provider in [
        json!({"provider": "open_ai", "model": "gpt-6.3-astra"}),
        json!({"provider": "gemini", "model": "gemini-4-carbon"}),
        bedrock(json!({"how": "api_key"})),
        bedrock(access_key),
    ] {
        turn_on(&admin, &model, provider.clone(), true).await;
        model.will([Act::Use("edit_report", title("Sales")), Act::Say("Done."), Act::Say("Bye.")]);
        let said = ask(&admin, &home, &Value::Null, &sales(), "Change it").await;
        assert_eq!((said.text(), said.of("report").len()), ("Done.".into(), 1), "{provider}");
        ask(&admin, &home, &said.chat(), &said.of("report")[0]["report"], "Bye").await;
        let requests = model.requests();
        assert_eq!(requests.len(), 3);
        let headers = &requests[2].headers;
        let body = &requests[2].body;
        let sent = body.to_string();
        match provider["provider"].as_str().unwrap() {
            "open_ai" => {
                assert_eq!(headers["authorization"], "Bearer sk-secret");
                assert_eq!((&body["store"], &body["stream"]), (&json!(false), &json!(true)));
                let kinds: Vec<_> = body["input"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|i| i["type"].as_str().or(i["role"].as_str()).unwrap())
                    .collect();
                let wanted = [
                    "user",
                    "reasoning",
                    "function_call",
                    "function_call_output",
                    "reasoning",
                    "message",
                    "user",
                ];
                assert_eq!(kinds, wanted);
            }
            "gemini" => {
                assert_eq!(headers["x-goog-api-key"], "sk-secret");
                assert_eq!(body["store"], false);
                assert!(!sent.contains("additionalProperties") && sent.contains("signed"));
                let kinds: Vec<_> = body["input"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|i| i["type"].as_str().unwrap())
                    .collect();
                let wanted = [
                    "user_input",
                    "thought",
                    "function_call",
                    "function_result",
                    "thought",
                    "model_output",
                    "user_input",
                ];
                assert_eq!(kinds, wanted);
            }
            _ => {
                let path = &requests[2].path;
                assert!(path.contains("/model/eu.anthropic.claude-opus-5-6/invoke"), "{path}");
                assert!(body.get("fallbacks").is_none() && sent.contains("signed"));
                let auth = headers["authorization"].to_str().unwrap();
                if provider["sign_in"]["how"] == "api_key" {
                    assert_eq!(auth, "Bearer sk-secret");
                } else {
                    assert!(auth.starts_with("AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/"), "{auth}");
                    assert!(auth.contains("/eu-west-1/bedrock/") && !auth.contains("sk-secret"));
                }
            }
        }
        for (act, why) in [(Act::CutOff, "too long"), (Act::Fail(403), "credentials")] {
            model.will([act]);
            ask(&admin, &home, &Value::Null, &sales(), "x").await.failed(why);
        }
        model.requests();
    }

    // On Bedrock another model answers after a refusal, and goes on answering.
    model.will([Act::Refuse, Act::Say("Instead."), Act::Say("Again.")]);
    let said = ask(&admin, &home, &Value::Null, &sales(), "Hm").await;
    assert_eq!(said.text(), "Instead.");
    ask(&admin, &home, &said.chat(), &sales(), "Hm").await;
    let paths: Vec<String> = model.requests().into_iter().map(|r| r.path).collect();
    assert!(paths[0].contains("opus-5-6") && paths[1].contains("opus-4-8"), "{paths:?}");
    drop(server);
}

#[tokio::test]
async fn the_settings() {
    let (server, model, admin) = setup("assistant_settings").await;
    let designer = server.user("dora", Role::Designer, true).await;
    assert_eq!(designer.get("/ai/settings").await.status, StatusCode::FORBIDDEN);
    let start = admin.get("/ai/settings").await.ok();
    assert_eq!(
        (&start["mcp_enabled"], &start["assistant_enabled"]),
        (&json!(false), &json!(false))
    );
    assert_eq!(designer.put("/ai/settings", start.clone()).await.status, StatusCode::FORBIDDEN);

    let bad = StatusCode::UNPROCESSABLE_ENTITY;
    configure(&admin, json!({"assistant_enabled": true})).await.refused(bad, "choose a provider");
    configure(&admin, json!({"provider": anthropic()})).await.refused(bad, "enter the key");
    let on = json!({"provider": anthropic(), "secret": " sk-secret ", "assistant_enabled": true});
    model.will([Act::Fail(401)]);
    configure(&admin, on.clone()).await.refused(bad, "did not accept the credentials");
    assert_eq!(admin.get("/ai/settings").await.ok()["provider"], Value::Null);
    model.will([Act::Say("OK")]);
    configure(&admin, on).await.ok();

    // The key stays inside, and is only used for what it was entered for.
    let shown = admin.get("/ai/settings").await.ok();
    assert!(!shown.to_string().contains("sk-secret") && shown["secret_lost"] == false);
    model.requests();
    configure(&admin, json!({"mcp_enabled": true})).await.ok();
    assert_eq!(model.requests().len(), 0);
    let other = json!({"provider": {"provider": "open_ai", "model": "gpt-6-luna"}});
    configure(&admin, other).await.refused(bad, "enter the key");
    let model_only = json!({"provider": {"provider": "anthropic", "model": "claude-sonnet-5-6"}});
    model.will([Act::Say("OK")]);
    configure(&admin, model_only).await.ok();
    assert_eq!(model.requests()[0].headers["authorization"], "Bearer sk-secret");

    // Two admins at once.
    admin.put("/ai/settings", start).await.refused(StatusCode::CONFLICT, "someone else");

    // Turning things off works without the provider, and removing it forgets the key.
    configure(&admin, json!({"assistant_enabled": false})).await.ok();
    assert_eq!(designer.get("/ai").await.ok()["assistant"], Value::Null);
    configure(&admin, json!({"provider": null})).await.ok();
    let left = sqlx::query_scalar("SELECT secret FROM ai_settings");
    let left: Option<Vec<u8>> = left.fetch_one(&server.app.db).await.unwrap();
    assert_eq!(left, None);
}

/// Stands in for Claude Code. It keeps what it was started with, and calls its tools like the
/// real one.
const CLAUDE_CODE: &str = r#"#!/bin/bash
cd "$(dirname "$0")"
text=$(cat); echo "$text" >> said; echo "$*" | tr '\n' ' ' >> started; echo >> started; env >> environment
url=$(echo "$*" | grep -o 'http://127[^"]*')
tool() {
  curl -s -H "Authorization: Bearer $1" -H 'Content-Type: application/json' "$url" \
    -d "{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"tools/call\",\"params\":{\"name\":\"edit_report\",\"arguments\":$2}}" >> tools
}
n=$(wc -l < started)
echo '{"type":"system","subtype":"init","session_id":"session-'$n'"}'
case "$(echo "$text" | tail -n 1)" in
  *limit*) echo '{"type":"result","subtype":"success","is_error":true,"result":"Your limit resets at 3pm"}'; exit 1;;
  *vanish*) exit 1;;
  *slow*) sleep 60;;
  *title*)
    tool wrong '{}'
    tool "$NIRAL_TOKEN" '{"edits":[{"old_text":"\"Hello\"","new_text":"\"Sales\""}]}';;
esac
echo '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Done."}}}'
echo '{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","result":"Done."}'
"#;

#[tokio::test]
async fn claude_code_works_for_the_admin_who_turned_it_on() {
    use std::os::unix::fs::PermissionsExt;
    let place = std::env::temp_dir().join(format!("niral-claude-code-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&place);
    std::fs::create_dir_all(&place).unwrap();
    let program = place.join("claude");
    std::fs::write(&program, CLAUDE_CODE).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let kept = |name: &str| std::fs::read_to_string(place.join(name)).unwrap_or_default();

    let server = Server::with("assistant_claude_code", |config| {
        config.claude_code = Some(program.clone());
    })
    .await;
    let admin = server.user("admin", Role::Admin, true).await;
    let other = server.user("other", Role::Admin, true).await;
    let home = folder(&admin, "Home", &[]).await;
    let provider = json!({"provider": "claude_code", "model": "opus"});
    let form = json!({"assistant_enabled": true, "provider": provider});
    assert_eq!(configure(&admin, form).await.status, StatusCode::NO_CONTENT);

    let said = ask(&admin, &home, &Value::Null, &sales(), "Change the title").await;
    assert_eq!(
        (said.text(), said.of("tool").len(), said.of("report").len()),
        ("Done.".into(), 1, 1)
    );
    assert!(said.of("report")[0].to_string().contains("\"text\":\"Sales\""));
    assert!(
        kept("tools").contains("The report was changed") || kept("tools").contains("No problems")
    );
    let started = kept("started");
    let last = started.lines().last().unwrap();
    assert!(last.contains("--model=opus") && !last.contains("--resume"), "{last}");
    // Neither the token nor the secrets of the server can be seen.
    assert!(last.contains("Bearer ${NIRAL_TOKEN}") && !kept("environment").contains("REPORTER_"));

    // It goes on after the last answer that was finished.
    let chat = said.chat();
    ask(&admin, &home, &chat, &sales(), "limit").await.failed("Your limit resets at 3pm");
    ask(&admin, &home, &chat, &sales(), "vanish").await.failed("stopped without an answer");
    let said = ask(&admin, &home, &chat, &sales(), "Go on").await;
    assert_eq!(said.events[0]["fresh"], false);
    assert!(
        kept("started")
            .lines()
            .last()
            .unwrap()
            .trim()
            .ends_with("--resume session-2 --fork-session")
    );

    // It is the sign-in of one person, also after someone else saved the settings.
    assert_eq!(
        configure(&other, json!({"mcp_enabled": true})).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(other.get("/ai").await.ok()["assistant"], Value::Null);
    let form = json!({"folder_id": home, "definition": sales(), "text": "Hello"});
    assert_eq!(other.post("/ai/chat", form).await.status, StatusCode::FORBIDDEN);
    assert_eq!(admin.get("/ai").await.ok()["assistant"]["model"], "opus");

    // Without the setting of the server it cannot be chosen.
    let (_server, _model, admin) = setup("assistant_no_claude_code").await;
    assert_eq!(admin.get("/ai/settings").await.ok()["claude_code"], false);
    let form = json!({"assistant_enabled": true, "provider": provider});
    assert_eq!(configure(&admin, form).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    std::fs::remove_dir_all(&place).unwrap();
}
