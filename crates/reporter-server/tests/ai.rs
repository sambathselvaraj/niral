//! AI tools that connect to the server.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::*;
use http_body_util::BodyExt;
use reporter_server::auth::Role;
use serde_json::{Value, json};
use tower::ServiceExt;

const NEW: &str = "2026-07-28";

async fn switch(server: &Server, mcp: bool, rows: bool) {
    let sql = "UPDATE ai_settings SET mcp_enabled = $1, mcp_rows = $2";
    sqlx::query(sql).bind(mcp).bind(rows).execute(&server.app.db).await.unwrap();
}

async fn key(client: &Client) -> String {
    text(&client.post("/ai/keys", json!({"name": "test", "days": 30})).await.ok())
}

/// A request from outside of the web app.
async fn outside(
    server: &Server,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Reply {
    let mut request = Request::builder().method(method).uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request.body(Body::from(body.to_owned())).unwrap();
    let reply = server.router.clone().oneshot(request).await.unwrap();
    Reply {
        status: reply.status(),
        headers: reply.headers().clone(),
        bytes: reply.into_body().collect().await.unwrap().to_bytes().to_vec(),
    }
}

/// Calls a method the way that clients did before 2026-07-28.
async fn old(server: &Server, key: &str, method: &str, params: Value) -> Reply {
    let bearer = format!("Bearer {key}");
    let headers = [
        ("authorization", bearer.as_str()),
        ("content-type", "application/json"),
        ("mcp-protocol-version", "2025-11-25"),
    ];
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    outside(server, "POST", "/mcp", &headers, &body.to_string()).await
}

/// Runs a tool and returns whether it worked, and its text.
async fn run(server: &Server, key: &str, name: &str, arguments: Value) -> (bool, String) {
    let params = json!({"name": name, "arguments": arguments});
    let answer = old(server, key, "tools/call", params).await.ok();
    let result = &answer["result"];
    (result["isError"] == json!(false), text(&result["content"][0]["text"]))
}

#[track_caller]
fn worked((ok, text): (bool, String)) -> String {
    assert!(ok, "{text}");
    text
}

#[track_caller]
fn failed((ok, text): (bool, String), why: &str) {
    assert!(!ok && text.contains(why), "{text}");
}

fn definition(name: &str) -> String {
    let columns =
        json!([{"name": "customer", "type": "text"}, {"name": "amount", "type": "decimal"}]);
    let rows = json!([["Anna", 12.5], ["Secret Ltd", 40]]);
    let source = json!({"type": "manual", "columns": columns, "rows": rows});
    report(name, json!([{"name": "Sales", "source": source}])).to_string()
}

#[tokio::test]
async fn clients_of_both_generations() {
    let server = Server::new("ai_protocol").await;
    let designer = server.user("dora", Role::Designer, false).await;
    switch(&server, true, false).await;
    let key = key(&designer).await;
    let bearer = format!("Bearer {key}");

    // With a handshake.
    for (asked, given) in [("2025-06-18", "2025-06-18"), (NEW, "2025-11-25"), ("1", "2025-11-25")] {
        let hello = json!({"protocolVersion": asked, "capabilities": {}, "clientInfo": {}});
        let headers = [("authorization", bearer.as_str())];
        let body = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": hello});
        let answer = outside(&server, "POST", "/mcp", &headers, &body.to_string()).await.ok();
        assert_eq!(answer["result"]["protocolVersion"], given);
        assert_eq!(answer["result"]["serverInfo"]["name"], "niral");
    }
    let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string();
    let headers = [("authorization", bearer.as_str())];
    let accepted = outside(&server, "POST", "/mcp", &headers, &note).await;
    assert_eq!((accepted.status, accepted.bytes.len()), (StatusCode::ACCEPTED, 0));
    assert_eq!(old(&server, &key, "ping", json!({})).await.ok()["result"], json!({}));
    let tools = old(&server, &key, "tools/list", json!({})).await.ok();
    let names: Vec<_> =
        tools["result"]["tools"].as_array().unwrap().iter().map(|t| &t["name"]).collect();
    assert!(names.contains(&&json!("edit_report")) && names.contains(&&json!("delete_report")));
    let unknown = old(&server, &key, "resources/list", json!({})).await;
    assert_eq!(unknown.status, StatusCode::OK);
    assert_eq!(unknown.json()["error"]["code"], -32601);

    // Without one.
    let new = async |method: &str, name: Option<&str>, change: &[(&str, &str)], meta: Value| {
        let mut headers = vec![
            ("authorization", bearer.as_str()),
            ("mcp-protocol-version", NEW),
            ("mcp-method", method),
        ];
        headers.extend(name.map(|n| ("mcp-name", n)));
        headers.retain(|(name, _)| !change.iter().any(|(n, _)| n == name));
        headers.extend(change.iter().filter(|(_, value)| !value.is_empty()));
        let mut params = json!({"_meta": meta});
        if method == "tools/call" {
            params["name"] = "list_folders".into();
        }
        let body = json!({"jsonrpc": "2.0", "id": "a", "method": method, "params": params});
        outside(&server, "POST", "/mcp", &headers, &body.to_string()).await
    };
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": NEW,
        "io.modelcontextprotocol/clientCapabilities": {}
    });
    let hello = new("server/discover", None, &[], meta.clone()).await.ok();
    assert_eq!(hello["result"]["supportedVersions"][0], NEW);
    assert_eq!(hello["result"]["resultType"], "complete");
    let tools = new("tools/list", None, &[], meta.clone()).await.ok();
    assert_eq!(tools["result"]["cacheScope"], "private");
    let encoded = format!("=?base64?{}?=", "bGlzdF9mb2xkZXJz");
    for name in ["list_folders", &encoded] {
        let folders = new("tools/call", Some(name), &[], meta.clone()).await.ok();
        assert_eq!(folders["result"]["content"][0]["text"], "[]");
    }
    let refused = async |reply: Reply, status: StatusCode, code: i32| {
        assert_eq!(reply.status, status);
        assert_eq!(reply.json()["error"]["code"], code, "{}", reply.json());
    };
    let bad = StatusCode::BAD_REQUEST;
    refused(new("ping", None, &[], meta.clone()).await, StatusCode::NOT_FOUND, -32601).await;
    refused(new("tools/call", Some("other"), &[], meta.clone()).await, bad, -32020).await;
    refused(new("tools/call", None, &[], meta.clone()).await, bad, -32020).await;
    refused(new("tools/list", None, &[("mcp-method", "")], meta.clone()).await, bad, -32020).await;
    refused(new("tools/list", None, &[], json!({})).await, bad, -32020).await;
    let other = [("mcp-protocol-version", "2025-11-25")];
    refused(new("tools/list", None, &other, meta.clone()).await, bad, -32020).await;
    let future = json!({"io.modelcontextprotocol/protocolVersion": "2030-01-01"});
    let reply = new("tools/list", None, &[], future).await;
    assert_eq!(reply.json()["error"]["data"]["supported"][0], NEW);
    refused(reply, bad, -32022).await;

    let headers = [("authorization", bearer.as_str())];
    for (body, code) in [("{", -32700), ("[]", -32600), ("{\"id\": 1}", -32600)] {
        refused(outside(&server, "POST", "/mcp", &headers, body).await, bad, code).await;
    }
    for method in ["GET", "DELETE"] {
        let reply = outside(&server, method, "/mcp", &headers, "").await;
        assert_eq!(reply.status, StatusCode::METHOD_NOT_ALLOWED);
    }
}

#[tokio::test]
async fn who_may_connect() {
    let server = Server::new("ai_access").await;
    let mut admin = server.user("admin", Role::Admin, true).await;
    let designer = server.user("dora", Role::Designer, false).await;
    let viewer = server.user("vic", Role::Viewer, false).await;
    let form = json!({"name": "laptop", "days": 30});

    // Off, which it is until an admin turns it on.
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string();
    let anyone =
        async |headers: &[(&str, &str)]| outside(&server, "POST", "/mcp", headers, &list).await;
    let resource = "/.well-known/oauth-protected-resource/mcp";
    assert_eq!(anyone(&[]).await.status, StatusCode::NOT_FOUND);
    assert_eq!(outside(&server, "GET", resource, &[], "").await.status, StatusCode::NOT_FOUND);
    assert_eq!(designer.get("/ai").await.ok()["mcp"], Value::Null);
    let off = designer.post("/ai/keys", form.clone()).await;
    off.refused(StatusCode::UNPROCESSABLE_ENTITY, "not turned on");

    switch(&server, true, false).await;
    assert_eq!(designer.get("/ai").await.ok()["mcp"], format!("{ORIGIN}/mcp"));
    assert_eq!(viewer.get("/ai").await.ok()["mcp"], Value::Null);
    let reply = anyone(&[]).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    let how = reply.headers[header::WWW_AUTHENTICATE].to_str().unwrap();
    assert!(how.contains(&format!("resource_metadata=\"{ORIGIN}{resource}\"")), "{how}");
    let about = outside(&server, "GET", resource, &[], "").await.ok();
    assert_eq!(about["resource"], format!("{ORIGIN}/mcp"));
    assert_eq!(about["authorization_servers"], json!([ORIGIN]));
    for path in ["/.well-known/openid-configuration", "/.well-known/x/y"] {
        assert_eq!(outside(&server, "GET", path, &[], "").await.status, StatusCode::NOT_FOUND);
    }

    // The session of a browser is no use here, and neither are pages on other sites.
    let cookie = designer.cookie.clone().unwrap();
    assert_eq!(anyone(&[("cookie", &cookie)]).await.status, StatusCode::UNAUTHORIZED);
    let secret = key(&designer).await;
    assert!(secret.starts_with("niral_"));
    let bearer = format!("Bearer {secret}");
    let auth = ("authorization", bearer.as_str());
    assert_eq!(anyone(&[auth]).await.status, StatusCode::OK);
    assert_eq!(anyone(&[auth, ("origin", ORIGIN)]).await.status, StatusCode::OK);
    let foreign = anyone(&[auth, ("origin", "https://evil.example")]).await;
    assert_eq!(foreign.status, StatusCode::FORBIDDEN);
    assert_eq!(anyone(&[("authorization", "Bearer x")]).await.status, StatusCode::UNAUTHORIZED);
    viewer.post("/ai/keys", form.clone()).await.refused(StatusCode::FORBIDDEN, "viewers");
    for wrong in [json!({"name": "", "days": 30}), json!({"name": "a", "days": 0})] {
        assert_eq!(designer.post("/ai/keys", wrong).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    // People see and remove only their own.
    let keys = designer.get("/ai/access").await.ok();
    assert_eq!((&keys[0]["is_key"], &keys[0]["name"]), (&json!(true), &json!("test")));
    assert!(!keys[0]["last_used_at"].is_null() && !keys.to_string().contains(&secret[6..]));
    let path = format!("/ai/access/{}", text(&keys[0]["id"]));
    assert_eq!(admin.get("/ai/access").await.ok(), json!([]));
    assert_eq!(admin.call("DELETE", &path, Value::Null).await.status, StatusCode::NOT_FOUND);
    designer.call("DELETE", &path, Value::Null).await.ok();
    assert_eq!(anyone(&[auth]).await.status, StatusCode::UNAUTHORIZED);

    // What an admin does to an account counts at once.
    let change = async |role: &str, disabled: bool, password: Value| {
        let form = json!({"display_name": "Dora", "role": role, "can_write_code": false,
            "disabled": disabled, "password": password});
        admin.put(&format!("/users/{}", designer.id), form).await.ok();
    };
    for (role, disabled, password, status) in [
        ("viewer", false, Value::Null, StatusCode::FORBIDDEN),
        ("designer", true, Value::Null, StatusCode::UNAUTHORIZED),
        ("designer", false, json!("another password"), StatusCode::UNAUTHORIZED),
    ] {
        let mut designer =
            Client { router: server.router.clone(), cookie: None, id: String::new() };
        designer.sign_in("dora", PASSWORD).await;
        let bearer = format!("Bearer {}", key(&designer).await);
        let auth = [("authorization", bearer.as_str())];
        assert_eq!(anyone(&auth).await.status, StatusCode::OK);
        change(role, disabled, password).await;
        assert_eq!(anyone(&auth).await.status, status);
        change("designer", false, Value::Null).await;
    }

    // Changing one's own password ends them too, but not the session that does it.
    let bearer = format!("Bearer {}", key(&admin).await);
    let auth = [("authorization", bearer.as_str())];
    let form = json!({"current": PASSWORD, "new": "another password"});
    admin.put("/me/password", form).await.ok();
    assert_eq!(anyone(&auth).await.status, StatusCode::UNAUTHORIZED);
    admin.get("/me").await.ok();

    // An expired key, and too many calls.
    let bearer = format!("Bearer {}", key(&admin).await);
    let auth = [("authorization", bearer.as_str())];
    for _ in 0..110 {
        anyone(&auth).await;
    }
    let sql = "UPDATE ai_access SET expires_at = now()";
    let expire = sqlx::query(sql);
    assert_eq!(anyone(&auth).await.status, StatusCode::OK);
    for _ in 0..10 {
        anyone(&auth).await;
    }
    assert_eq!(anyone(&auth).await.status, StatusCode::TOO_MANY_REQUESTS);
    expire.execute(&server.app.db).await.unwrap();
    assert_eq!(anyone(&auth).await.status, StatusCode::UNAUTHORIZED);
    admin.sign_in("admin", "another password").await;
}

#[tokio::test]
async fn the_life_of_a_report() {
    let server = Server::new("ai_reports").await;
    let admin = server.user("admin", Role::Admin, true).await;
    let designer = server.user("dora", Role::Designer, false).await;
    let coder = server.user("cody", Role::Designer, true).await;
    let shared = folder(&admin, "Sales", &[(&designer, "edit"), (&coder, "manage")]).await;
    folder(&admin, "Private", &[]).await;
    switch(&server, true, true).await;
    let (mine, codes) = (key(&designer).await, key(&coder).await);

    let folders = worked(run(&server, &mine, "list_folders", Value::Null).await);
    assert!(folders.contains(&shared) && !folders.contains("Private"), "{folders}");
    let new = json!({"folder_id": shared, "name": "By AI", "format": "definition",
        "content": definition("ignored")});
    let made = worked(run(&server, &mine, "create_report", new).await);
    assert!(made.contains("version 1") && made.contains("No problems"), "{made}");
    let id = made.split("the id ").nth(1).unwrap()[..36].to_owned();
    let contents = json!({"folder_id": shared});
    let contents = worked(run(&server, &mine, "list_folder_contents", contents).await);
    assert!(contents.contains("By AI") && contents.contains(&id), "{contents}");

    // What it reads is what it can change.
    let read = async |arguments: Value| worked(run(&server, &mine, "read_report", arguments).await);
    let shown = read(json!({"report_id": id})).await;
    assert!(shown.contains("Version: 1") && shown.contains("Format: definition"), "{shown}");
    let line = shown.lines().find(|l| l.contains("Hello")).unwrap().trim().to_owned();
    let edit = |version: i32, old: &str, new: &str| {
        json!({"report_id": id, "base_version": version,
            "edits": [{"old_text": old, "new_text": new}]})
    };
    let changed = line.replace("Hello", r#"=sum(fields.amount, \"Sales\")"#);
    let saved = worked(run(&server, &mine, "edit_report", edit(1, &line, &changed)).await);
    assert!(saved.contains("version 2"), "{saved}");
    let stale = run(&server, &mine, "edit_report", edit(1, &line, "")).await;
    failed(stale, "somebody saved version 2");
    failed(run(&server, &mine, "edit_report", edit(2, "nowhere", "")).await, "nothing was changed");
    let broken = edit(2, "=sum(", "=summ(");
    let broken = worked(run(&server, &mine, "edit_report", broken).await);
    assert!(broken.contains("version 3") && broken.contains("- title"), "{broken}");
    worked(run(&server, &mine, "edit_report", edit(3, "=summ(", "=sum(")).await);
    assert!(read(json!({"report_id": id, "version": 1})).await.contains("Hello"));

    // Looking at the result, with and without the data.
    let look = async |name: &str| {
        let arguments = json!({"report_id": id, "dataset": "Sales"});
        let mut arguments = arguments.as_object().unwrap().clone();
        if name == "preview_report" {
            arguments.remove("dataset");
        }
        worked(run(&server, &mine, name, Value::Object(arguments)).await)
    };
    let (preview, sample) = (look("preview_report").await, look("get_sample_data").await);
    assert!(
        preview.contains("Page 1 of 1, 210 x 297 mm") && preview.contains("\"52.5"),
        "{preview}"
    );
    assert!(sample.contains("Secret Ltd") && sample.contains("\"row_count\":2"), "{sample}");
    switch(&server, true, false).await;
    let (preview, sample) = (look("preview_report").await, look("get_sample_data").await);
    assert!(preview.contains("An admin has not allowed") && !preview.contains("52.5"), "{preview}");
    assert!(!sample.contains("Secret") && !sample.contains("row_count"), "{sample}");
    assert!(sample.contains("customer"), "{sample}");

    // Scripts need the same permission as in the app.
    let script = read(json!({"report_id": id, "as_script": true})).await;
    let script = script.split_once("\n\n").unwrap().1;
    assert!(script.contains("fn layout("), "{script}");
    let rewrite =
        json!({"report_id": id, "base_version": 4, "format": "script", "content": script});
    failed(
        run(&server, &mine, "write_report", rewrite.clone()).await,
        "may not add or change scripts",
    );
    worked(run(&server, &codes, "write_report", rewrite).await);
    assert!(read(json!({"report_id": id})).await.contains("Format: script"));

    // Publishing and deleting need more than changing.
    let publish = json!({"report_id": id, "version": 5});
    failed(run(&server, &mine, "publish_report", publish.clone()).await, "manage");
    worked(run(&server, &codes, "publish_report", publish).await);
    failed(run(&server, &mine, "delete_report", json!({"report_id": id})).await, "manage");
    worked(run(&server, &codes, "delete_report", json!({"report_id": id})).await);
    failed(run(&server, &mine, "read_report", json!({"report_id": id})).await, "not found");

    failed(run(&server, &mine, "read_report", json!({"report": id})).await, "arguments");
    failed(run(&server, &mine, "list_folders", json!({"x": 1})).await, "arguments");
    let unknown = old(&server, &mine, "tools/call", json!({"name": "drop_database"})).await.ok();
    assert_eq!(unknown["error"]["code"], -32602);
}

#[tokio::test]
async fn data_that_models_can_use() {
    let server = Server::new("ai_data").await;
    let admin = server.user("admin", Role::Admin, true).await;
    let designer = server.user("dora", Role::Designer, true).await;
    let home = folder(&admin, "Sales", &[(&designer, "edit")]).await;
    let id = connection(&admin, &[]).await;
    switch(&server, true, false).await;
    let mine = key(&designer).await;
    let tables = json!({"connection_id": id});
    assert_eq!(worked(run(&server, &mine, "list_connections", json!({})).await), "[]");
    failed(run(&server, &mine, "list_tables", tables.clone()).await, "may not use");
    let grants = json!({"users": [designer.id], "groups": []});
    admin.put(&format!("/connections/{id}/grants"), grants).await.ok();
    let listed = worked(run(&server, &mine, "list_connections", json!({})).await);
    assert!(listed.contains(&id) && !listed.contains("127.0.0.1"), "{listed}");
    worked(run(&server, &mine, "list_tables", tables).await);
    let missing = json!({"connection_id": id, "schema": "public", "table": "nothing"});
    failed(run(&server, &mine, "describe_table", missing).await, "does not exist");

    // The message of a database can hold data, so it is only passed on if rows are.
    let sql = "SELECT CAST('Secret' || 'Value' AS integer) AS n";
    let query = json!([{"name": "Q", "source": {"type": "query", "connection": id, "sql": sql}}]);
    let new = json!({"folder_id": home, "name": "Q", "format": "definition",
        "content": report("Q", query).to_string()});
    let made = worked(run(&server, &mine, "create_report", new).await);
    let report = made.split("the id ").nth(1).unwrap()[..36].to_owned();
    let sample = json!({"report_id": report, "dataset": "Q"});
    let (ok, message) = run(&server, &mine, "get_sample_data", sample.clone()).await;
    assert!(!ok && !message.contains("SecretValue") && message.contains("admin"), "{message}");
    switch(&server, true, true).await;
    failed(run(&server, &mine, "get_sample_data", sample).await, "SecretValue");

    // A script can turn values into names of columns, and a pick list tells what is in it.
    let script = "rows.map(|r| { let m = #{}; m[r.who] = 1; m })";
    let source = json!({"type": "manual", "columns": [{"name": "who", "type": "text"}],
        "rows": [["SecretValue"]]});
    let plain = json!({"name": "P", "source": source});
    let turned = json!({"name": "T", "source": source, "transform": script});
    let shared = json!({"folder_id": home, "definition": turned});
    let shared = text(&designer.post("/datasets", shared).await.ok());
    let shared = json!({"name": "S", "source": {"type": "shared", "id": shared}});
    let mut asks = common::report("Asks", json!([plain, turned, shared]));
    asks["parameters"] = json!([{"name": "who", "type": "text",
        "options": {"from": "dataset", "dataset": "P", "value": "who", "label": "who"}}]);
    let form = json!({"folder_id": home, "definition": asks});
    let id = text(&designer.post("/reports", form).await.ok());
    let look = async |dataset: &str, who: &str| {
        let form = json!({"report_id": id, "dataset": dataset, "parameters": {"who": who}});
        run(&server, &mine, "get_sample_data", form).await
    };
    assert!(worked(look("T", "SecretValue").await).contains("\"name\":\"SecretValue\""));
    failed(look("T", "Other").await, "not one of the choices");
    switch(&server, true, false).await;
    for dataset in ["P", "T", "S"] {
        let shown = worked(look(dataset, "SecretValue").await);
        assert!(shown.contains("\"name\":\"who\"") && !shown.contains("SecretValue"), "{shown}");
        assert_eq!(worked(look(dataset, "Other").await), shown);
    }
}

/// Models copy these, so they have to work as they are.
#[tokio::test]
async fn examples_of_the_reference() {
    let server = Server::new("ai_reference").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let home = folder(&admin, "Home", &[]).await;
    switch(&server, true, true).await;
    let key = key(&admin).await;
    let reference = worked(run(&server, &key, "get_report_reference", json!({})).await);
    let blocks = |language: &str| -> Vec<String> {
        let start = format!("```{language}\n");
        let blocks = reference.split(&start).skip(1);
        blocks.map(|rest| rest.split("```\n").next().unwrap().to_owned()).collect()
    };
    let (json_blocks, scripts) = (blocks("json"), blocks("rust"));
    assert_eq!((json_blocks.len(), scripts.len()), (3, 1));
    let mut whole: Value = serde_json::from_str(&json_blocks[0]).unwrap();
    let mut matrix: Value = serde_json::from_str(&json_blocks[1]).unwrap();
    matrix["y"] = 135_000.into();
    whole["body"]["items"].as_array_mut().unwrap().push(matrix);
    let _: reporter_engine::model::Source = serde_json::from_str(&json_blocks[2]).unwrap();
    let whole = whole.to_string();
    for (i, (format, content)) in
        [("definition", &json_blocks[0]), ("definition", &whole), ("script", &scripts[0])]
            .into_iter()
            .enumerate()
    {
        let new = json!({"folder_id": home, "name": format!("Example {i}"), "format": format, "content": content});
        let made = worked(run(&server, &key, "create_report", new).await);
        assert!(made.contains("No problems"), "{made}");
        let id = &made.split("the id ").nth(1).unwrap()[..36];
        let preview = json!({"report_id": id});
        let preview = worked(run(&server, &key, "preview_report", preview).await);
        assert!(preview.contains("No warnings.") && preview.contains("Anna"), "{preview}");
    }
}

/// A tool that signs in with the browser.
struct Program<'s> {
    server: &'s Server,
    id: String,
    back: &'static str,
}

const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
/// Its hash, from the example in RFC 7636.
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

impl<'s> Program<'s> {
    async fn register(server: &'s Server, back: &'static str) -> Self {
        let form = json!({"client_name": "Robot", "redirect_uris": [back]}).to_string();
        let json = [("content-type", "application/json")];
        let made = outside(server, "POST", "/oauth/register", &json, &form).await;
        assert_eq!(made.status, StatusCode::CREATED);
        Program { server, id: text(&made.json()["client_id"]), back }
    }

    fn wish(&self) -> Value {
        json!({
            "response_type": "code", "client_id": self.id, "redirect_uri": self.back,
            "code_challenge": CHALLENGE, "code_challenge_method": "S256", "state": "a&b",
            "resource": format!("{ORIGIN}/mcp")
        })
    }

    async fn code(&self, person: &Client) -> String {
        let mut form = self.wish();
        form["agreed"] = true.into();
        let back = text(&person.post("/ai/request", form).await.ok());
        assert!(back.starts_with(self.back) && back.contains("state=a%26b"), "{back}");
        assert!(back.contains("iss=http%3A%2F%2Freports.test"), "{back}");
        back.split("code=").nth(1).unwrap().split('&').next().unwrap().to_owned()
    }

    async fn token(&self, form: &[(&str, &str)]) -> Reply {
        let mut form = form.to_vec();
        if !form.iter().any(|(name, _)| *name == "client_id") {
            form.push(("client_id", &self.id));
        }
        let form: Vec<String> =
            form.iter().map(|(name, value)| format!("{name}={value}")).collect();
        let kind = [("content-type", "application/x-www-form-urlencoded")];
        outside(self.server, "POST", "/oauth/token", &kind, &form.join("&")).await
    }

    async fn collect(&self, code: &str) -> Reply {
        let grant = ("grant_type", "authorization_code");
        self.token(&[grant, ("code", code), ("code_verifier", VERIFIER)]).await
    }

    async fn renew(&self, refresh: &Value) -> Reply {
        let refresh = refresh.as_str().unwrap();
        self.token(&[("grant_type", "refresh_token"), ("refresh_token", refresh)]).await
    }
}

async fn status(server: &Server, token: &Value) -> StatusCode {
    old(server, token.as_str().unwrap(), "ping", json!({})).await.status
}

#[tokio::test]
async fn signing_in_with_the_browser() {
    let server = Server::new("ai_oauth").await;
    let designer = server.user("dora", Role::Designer, false).await;
    let viewer = server.user("vic", Role::Viewer, false).await;
    let discovery = "/.well-known/oauth-authorization-server";
    assert_eq!(outside(&server, "GET", discovery, &[], "").await.status, StatusCode::NOT_FOUND);
    switch(&server, true, false).await;
    let about = outside(&server, "GET", discovery, &[], "").await.ok();
    assert_eq!(about["issuer"], ORIGIN);
    assert_eq!(about["code_challenge_methods_supported"], json!(["S256"]));

    let json = [("content-type", "application/json")];
    for bad in [json!([]), json!(["http://evil.example/"]), json!(["javascript:alert(1)"])] {
        let form = json!({"redirect_uris": bad}).to_string();
        let reply = outside(&server, "POST", "/oauth/register", &json, &form).await;
        assert_eq!(reply.json()["error"], "invalid_redirect_uri");
    }

    // What the person sees, and what is refused before anything is sent anywhere.
    let robot = Program::register(&server, "http://localhost:5000/callback").await;
    let ask = async |person: &Client, change: &[(&str, &str)]| {
        let mut wish = robot.wish();
        for (name, value) in change {
            wish[*name] = (*value).into();
        }
        let query: Vec<String> = wish
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, value)| format!("{name}={}", value.as_str().unwrap().replace('&', "%26")))
            .collect();
        person.get(&format!("/ai/request?{}", query.join("&"))).await
    };
    let shown = ask(&designer, &[("redirect_uri", "http://localhost:6000/callback")]).await.ok();
    let wanted = json!({"tool": "Robot", "host": "localhost", "local": true, "days": 30});
    assert_eq!(shown, wanted);
    assert_eq!(ask(&server.stranger(), &[]).await.status, StatusCode::UNAUTHORIZED);
    ask(&viewer, &[]).await.refused(StatusCode::FORBIDDEN, "viewers");
    for (name, value, why) in [
        ("client_id", "00000000-0000-0000-0000-000000000000", "does not know"),
        ("redirect_uri", "https://evil.example/", "not its own"),
        ("redirect_uri", "http://localhost:5000/other", "not its own"),
        ("code_challenge_method", "plain", "not safe"),
        ("code_challenge", "", "not safe"),
        ("resource", "https://other.example/mcp", "another server"),
    ] {
        ask(&designer, &[(name, value)]).await.refused(StatusCode::UNPROCESSABLE_ENTITY, why);
    }
    let mut no = robot.wish();
    no["agreed"] = false.into();
    let back = text(&designer.post("/ai/request", no).await.ok());
    assert!(back.contains("error=access_denied") && !back.contains("code="), "{back}");

    // A code works once, and only for whoever started.
    let code = robot.code(&designer).await;
    let tokens = robot.collect(&code).await;
    assert_eq!(tokens.headers[header::CACHE_CONTROL], "no-store");
    let first = tokens.ok();
    assert_eq!(status(&server, &first["access_token"]).await, StatusCode::OK);
    assert_eq!(status(&server, &first["refresh_token"]).await, StatusCode::UNAUTHORIZED);
    assert_eq!(robot.collect(&code).await.json()["error"], "invalid_grant");
    let grant = ("grant_type", "authorization_code");
    for wrong in [
        ("code_verifier", "wrong"),
        ("client_id", "00000000-0000-0000-0000-000000000000"),
        ("redirect_uri", "http://localhost:5001/callback"),
    ] {
        let code = robot.code(&designer).await;
        let mut form = vec![grant, ("code", &code), wrong];
        if wrong.0 != "code_verifier" {
            form.push(("code_verifier", VERIFIER));
        }
        assert_eq!(robot.token(&form).await.json()["error"], "invalid_grant", "{wrong:?}");
        assert_eq!(robot.collect(&code).await.json()["error"], "invalid_grant", "{wrong:?}");
    }
    let other = [("grant_type", "password"), ("resource", "https://other.example/")];
    assert_eq!(robot.token(&other).await.json()["error"], "invalid_target");
    assert_eq!(robot.token(&other[..1]).await.json()["error"], "unsupported_grant_type");

    // Each refresh token works once, apart from a moment in which several windows may use it.
    let second = robot.renew(&first["refresh_token"]).await.ok();
    let third = robot.renew(&first["refresh_token"]).await.ok();
    for token in [&first, &second, &third] {
        assert_eq!(status(&server, &token["access_token"]).await, StatusCode::OK);
    }
    let later = "UPDATE ai_tokens SET used_at = used_at - interval '1 minute'";
    sqlx::query(later).execute(&server.app.db).await.unwrap();
    assert_eq!(robot.renew(&first["refresh_token"]).await.json()["error"], "invalid_grant");
    assert_eq!(status(&server, &third["access_token"]).await, StatusCode::UNAUTHORIZED);
    assert_eq!(robot.renew(&third["refresh_token"]).await.json()["error"], "invalid_grant");

    // The person, the tool or a new password can end it. Signing in again replaces it.
    let sign_in = async || {
        let code = robot.code(&designer).await;
        robot.collect(&code).await.ok()["access_token"].clone()
    };
    let (one, two) = (sign_in().await, sign_in().await);
    assert_eq!(status(&server, &one).await, StatusCode::UNAUTHORIZED);
    let listed = designer.get("/ai/access").await.ok();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!((&listed[0]["name"], &listed[0]["is_key"]), (&json!("Robot"), &json!(false)));
    let path = format!("/ai/access/{}", text(&listed[0]["id"]));
    designer.call("DELETE", &path, Value::Null).await.ok();
    assert_eq!(status(&server, &two).await, StatusCode::UNAUTHORIZED);
    let three = sign_in().await;
    let form = format!("token={}", three.as_str().unwrap());
    let kind = [("content-type", "application/x-www-form-urlencoded")];
    outside(&server, "POST", "/oauth/revoke", &kind, &form).await.ok();
    assert_eq!(status(&server, &three).await, StatusCode::UNAUTHORIZED);

    // Also when the tool has not collected its tokens yet.
    let waiting = robot.code(&designer).await;
    let form = json!({"current": PASSWORD, "new": "another password"});
    designer.put("/me/password", form).await.ok();
    assert_eq!(robot.collect(&waiting).await.json()["error"], "invalid_grant");

    // Turned off, nothing answers, and access comes back with the switch.
    let four = sign_in().await;
    switch(&server, false, false).await;
    assert_eq!(status(&server, &four).await, StatusCode::NOT_FOUND);
    assert_eq!(ask(&designer, &[]).await.status, StatusCode::NOT_FOUND);
    assert_eq!(robot.renew(&json!("x")).await.status, StatusCode::NOT_FOUND);
    switch(&server, true, false).await;
    assert_eq!(status(&server, &four).await, StatusCode::OK);

    // Tools that nobody ever agreed to are forgotten.
    Program::register(&server, "https://a.example/").await;
    let old = "UPDATE oauth_clients SET created_at = now() - interval '2 days'";
    sqlx::query(old).execute(&server.app.db).await.unwrap();
    reporter_server::runs::clean_up(&server.app).await.unwrap();
    let left = sqlx::query_scalar("SELECT count(*) FROM oauth_clients");
    let left: i64 = left.fetch_one(&server.app.db).await.unwrap();
    assert_eq!(left, 1);
    assert_eq!(status(&server, &four).await, StatusCode::OK);
}
