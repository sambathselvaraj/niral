//! Models through Claude Code, which is installed on this server and signed in there. It needs no
//! key, and is for the person whose sign-in it is.
//!
//! Claude Code runs the conversation itself and gets the tools of the assistant over MCP, from an
//! address that exists only while it works.

use super::mcp;
use super::talk::{Call, Halt, Hear, Rules, Say};
use super::tools::Tool;
use crate::crypto;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header::AUTHORIZATION};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdout, Command};
use tokio::sync::{mpsc, oneshot};

const NAME: &str = "Claude Code";
/// Thinking about a large report can take minutes without a word.
const LONGEST_SILENCE: Duration = Duration::from_secs(600);
/// What it gets of the environment of the server, which also holds passwords.
const PASSED_ON: [&str; 10] = [
    "HOME",
    "PATH",
    "USER",
    "LANG",
    "CLAUDE_CONFIG_DIR",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "NO_PROXY",
    "NODE_EXTRA_CA_CERTS",
    "SSL_CERT_FILE",
];
const TOKEN: &str = "NIRAL_TOKEN";

pub struct Talk {
    program: PathBuf,
    folder: PathBuf,
    model: String,
    system: String,
    tools: Arc<Vec<Tool>>,
    /// The session after each finished answer. Every answer starts a copy of the last one, so
    /// going back means using an earlier one.
    pub said: Vec<String>,
    working: Option<Working>,
}

/// The program while it answers. It ends when this is dropped.
struct Working {
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
    asked: mpsc::UnboundedReceiver<Asked>,
    /// The tools it waits for.
    open: Vec<(String, oneshot::Sender<Done>)>,
    session: String,
    _server: Server,
}

type Asked = (Call, oneshot::Sender<Done>);
/// The answer of a tool, and whether it failed.
type Done = (String, bool);

struct Server(tokio::task::JoinHandle<()>);

impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Talk {
    pub fn new(program: PathBuf, folder: PathBuf, model: &str, rules: Rules) -> Self {
        let Rules { system, tools } = rules;
        let system = if system.is_empty() { "Answer briefly.".into() } else { system };
        let tools = Arc::new(tools);
        Talk { program, folder, model: model.into(), system, tools, said: vec![], working: None }
    }

    pub fn forget(&mut self, len: usize) {
        self.working = None;
        self.said.truncate(len);
    }

    pub async fn next(&mut self, say: Say, hear: Hear<'_>) -> Result<Vec<Call>, Halt> {
        match say {
            Say::Person(text) => self.working = Some(self.start(&text).await?),
            Say::Answers(answers) => {
                let working = self.working.as_mut().ok_or("nothing is waiting".to_owned())?;
                for answer in answers {
                    let at = working.open.iter().position(|(id, _)| *id == answer.call.id);
                    if let Some(at) = at {
                        let _ = working.open.swap_remove(at).1.send((answer.text, answer.failed));
                    }
                }
            }
        }
        let working = self.working.as_mut().ok_or("nothing is running".to_owned())?;
        loop {
            let line = tokio::select! {
                Some((call, reply)) = working.asked.recv() => {
                    working.open.push((call.id.clone(), reply));
                    return Ok(vec![call]);
                }
                line = tokio::time::timeout(LONGEST_SILENCE, working.lines.next_line()) => line,
            };
            let Ok(Ok(Some(line))) = line else {
                self.working = None;
                let why = "stopped without an answer; the log of the server may have the reason";
                return Err(Halt::Failed(format!("{NAME} {why}")));
            };
            let Ok(event) = serde_json::from_str::<Value>(&line) else { continue };
            match event["type"].as_str().unwrap_or_default() {
                "system" if event["subtype"] == "init" => {
                    working.session = event["session_id"].as_str().unwrap_or_default().to_owned();
                }
                "stream_event" => {
                    let delta = &event["event"]["delta"];
                    if delta["type"] == "text_delta" {
                        hear(delta["text"].as_str().unwrap_or_default());
                    }
                }
                "result" => {
                    // It still has to store the conversation.
                    let _ =
                        tokio::time::timeout(Duration::from_secs(5), working.child.wait()).await;
                    let session = std::mem::take(&mut working.session);
                    self.working = None;
                    if event["stop_reason"] == "refusal" {
                        return Err(Halt::Refused);
                    }
                    if event["is_error"] == true || event["subtype"] != "success" {
                        return Err(trouble(&event));
                    }
                    self.said.push(session);
                    return Ok(Vec::new());
                }
                _ => {}
            }
        }
    }

    async fn start(&self, text: &str) -> Result<Working, Halt> {
        let failed = |what: &str, e: std::io::Error| {
            tracing::error!("{NAME}: {what}: {e}");
            Halt::Failed(format!("{NAME} could not be started on the server"))
        };
        tokio::fs::create_dir_all(&self.folder).await.map_err(|e| failed("its folder", e))?;
        let (ask, asked) = mpsc::unbounded_channel();
        let token = crypto::new_token()?.0;
        let (address, server) = serve(self.tools.clone(), token.clone(), ask)
            .await
            .map_err(|e| failed("the address for its tools", e))?;
        // The token stays out of the command, which everyone on the computer can see.
        let servers = json!({"mcpServers": {"niral": {"type": "http", "url": address,
            "headers": {"Authorization": format!("Bearer ${{{TOKEN}}}")}}}});
        let mut command = Command::new(&self.program);
        command
            .current_dir(&self.folder)
            .env_clear()
            .envs(PASSED_ON.iter().filter_map(|name| Some((name, std::env::var_os(name)?))))
            .env(TOKEN, token)
            .args(["-p", "--output-format=stream-json", "--include-partial-messages", "--verbose"])
            // Nothing of its own: no commands, files, settings or plugins of the person.
            .args(["--tools", "", "--allowedTools", "mcp__niral", "--permission-mode", "dontAsk"])
            .args(["--setting-sources", "", "--disable-slash-commands", "--strict-mcp-config"])
            .args(["--mcp-config", &servers.to_string(), "--system-prompt", &self.system])
            .args([&format!("--model={}", self.model), "--effort=medium"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        if let Some(session) = self.said.last() {
            command.args(["--resume", session, "--fork-session"]);
        }
        let mut child = command.spawn().map_err(|e| failed("starting it", e))?;
        let (Some(mut input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(Halt::Failed(format!("{NAME} could not be started on the server")));
        };
        // If it has stopped already, its output says why.
        let _ = input.write_all(text.as_bytes()).await;
        drop(input);
        let lines = BufReader::new(output).lines();
        let session = String::new();
        Ok(Working { child, lines, asked, open: Vec::new(), session, _server: server })
    }
}

/// Its own words say best what to do, such as when a limit ends.
fn trouble(event: &Value) -> Halt {
    let why = event["result"].as_str().or(event["errors"][0].as_str()).unwrap_or_default();
    tracing::warn!("{NAME} answered with an error: {} {why}", event["subtype"]);
    if why.is_empty() {
        return Halt::Failed(format!("{NAME} could not finish; try again"));
    }
    let short: String = why.chars().take(300).collect();
    Halt::Failed(format!("{NAME} says: {short}"))
}

struct Tools {
    list: Arc<Vec<Tool>>,
    token: String,
    ask: mpsc::UnboundedSender<Asked>,
}

/// Offers the tools on this computer only.
async fn serve(
    list: Arc<Vec<Tool>>,
    token: String,
    ask: mpsc::UnboundedSender<Asked>,
) -> std::io::Result<(String, Server)> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let address = format!("http://{}/", listener.local_addr()?);
    let state = Arc::new(Tools { list, token: format!("Bearer {token}"), ask });
    let router = Router::new()
        .route("/", post(answer))
        .layer(axum::extract::DefaultBodyLimit::max(20 << 20))
        .with_state(state);
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    Ok((address, Server(server)))
}

async fn answer(
    State(tools): State<Arc<Tools>>,
    headers: HeaderMap,
    Json(message): Json<Value>,
) -> Response {
    // The token is new for every answer, so there is nothing to learn from the time this takes.
    if headers.get(AUTHORIZATION).map(|v| v.as_bytes()) != Some(tools.token.as_bytes()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let id = message["id"].clone();
    if id.is_null() {
        return StatusCode::ACCEPTED.into_response();
    }
    let params = &message["params"];
    let result = match message["method"].as_str().unwrap_or_default() {
        "initialize" => mcp::hello(params),
        "ping" => json!({}),
        "tools/list" => json!({"tools": mcp::list(&tools.list)}),
        "tools/call" => {
            let (reply, done) = oneshot::channel();
            let call = Call {
                id: id.to_string(),
                name: params["name"].as_str().unwrap_or_default().to_owned(),
                arguments: params["arguments"].clone(),
            };
            let _ = tools.ask.send((call, reply));
            let (text, failed) =
                done.await.unwrap_or_else(|_| ("the person stopped this".into(), true));
            mcp::said(&text, failed)
        }
        other => return mcp::unknown(other, id),
    };
    Json(json!({"jsonrpc": "2.0", "id": id, "result": result})).into_response()
}
