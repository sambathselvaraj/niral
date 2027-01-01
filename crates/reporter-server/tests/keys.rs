//! API keys for running reports, and what programs can do with them.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::*;
use http_body_util::BodyExt;
use reporter_server::auth::Role;
use reporter_server::runs;
use serde_json::{Value, json};
use std::time::Duration;
use tower::ServiceExt;

/// A request like that of a program: no cookie, no `Origin`, only what is given.
async fn send(server: &Server, key: Option<&str>, method: &str, path: &str, body: &str) -> Reply {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(key) = key {
        request = request.header(header::AUTHORIZATION, format!("Bearer {key}"));
    }
    let request = request.body(Body::from(body.to_owned())).unwrap();
    let reply = server.router.clone().oneshot(request).await.unwrap();
    Reply {
        status: reply.status(),
        headers: reply.headers().clone(),
        bytes: reply.into_body().collect().await.unwrap().to_bytes().to_vec(),
    }
}

async fn get(server: &Server, key: &str, path: &str) -> Reply {
    send(server, Some(key), "GET", &format!("/api/v1{path}"), "").await
}

async fn post(server: &Server, key: &str, path: &str, body: Value) -> Reply {
    send(server, Some(key), "POST", &format!("/api/v1{path}"), &body.to_string()).await
}

/// `folders` is null for all of them.
async fn key(client: &Client, folders: Value) -> String {
    let form = json!({"name": "robot", "days": 30, "folders": folders});
    text(&client.post("/keys", form).await.ok())
}

async fn published(admin: &Client, folder: &str, definition: Value) -> String {
    let form = json!({"folder_id": folder, "definition": definition});
    let id = text(&admin.post("/reports", form).await.ok());
    admin.put(&format!("/reports/{id}/published"), json!({"version": 1})).await.ok();
    id
}

fn orders(connection: &str) -> Value {
    let sql = "SELECT n AS id FROM generate_series(1, :top) n";
    let source = json!({"type": "query", "connection": connection, "sql": sql});
    let mut definition = report("Orders", json!([{"name": "orders", "source": source}]));
    definition["parameters"] = json!([
        {"name": "top", "type": "integer", "required": true, "label": "How many"},
    ]);
    definition["body"]["items"] = json!([{"type": "tablix", "name": "T", "x": 0, "y": 0,
        "width": 20000, "height": 6000, "dataset": "orders", "columns": [20000],
        "row_groups": [{"group": {"name": "Row"}}],
        "rows": [{"height": 6000, "cells": [{"content": {"type": "text", "text": "=fields.id"}}]}]}]);
    definition
}

#[tokio::test]
async fn programs_run_reports() {
    let server = Server::new("keys_run").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let viewer = server.user("robot", Role::Viewer, false).await;
    let folder = folder(&admin, "Sales", &[(&viewer, "view")]).await;
    let connection = connection(&admin, &[]).await;
    let id = published(&admin, &folder, orders(&connection)).await;
    let key = key(&viewer, Value::Null).await;
    assert!(key.starts_with("niral_run_"));

    let asked = get(&server, &key, &format!("/reports/{id}/parameters")).await.ok();
    assert_eq!((&asked[0]["name"], &asked[0]["required"]), (&json!("top"), &json!(true)));

    // In one call.
    let file = format!("/reports/{id}/file");
    let pdf = post(&server, &key, &file, json!({"params": {"top": 3}})).await;
    assert_eq!(pdf.status, StatusCode::OK);
    assert!(pdf.bytes.starts_with(b"%PDF"));
    assert_eq!(pdf.headers[header::CONTENT_TYPE], "application/pdf");
    let name = pdf.headers[header::CONTENT_DISPOSITION].to_str().unwrap();
    assert_eq!(name, "attachment; filename*=UTF-8''Orders.pdf");
    let run = pdf.headers["niral-run"].to_str().unwrap();
    assert_eq!(get(&server, &key, &format!("/runs/{run}")).await.ok()["pages"], 1);
    let form = json!({"params": {"top": 3}, "format": "csv"});
    let csv = post(&server, &key, &file, form).await;
    let csv = String::from_utf8(csv.bytes).unwrap();
    assert_eq!(csv, "\u{feff}1\r\n2\r\n3\r\n");

    // Whatever is wrong is said, and never made up for.
    for (body, message) in [
        ("", "the report has problems"),
        (r#"{"params": {"top": "many"}}"#, "the report has problems"),
        (r#"{"parameters": {"top": 3}}"#, "unknown field `parameters`"),
        (r#"{"params": {"top": 3}, "format": "doc"}"#, "unknown variant `doc`"),
        ("top=3", "the request cannot be read"),
    ] {
        let reply = send(&server, Some(&key), "POST", &format!("/api/v1{file}"), body).await;
        reply.refused(StatusCode::UNPROCESSABLE_ENTITY, message);
    }
    let empty = post(&server, &key, &file, json!({})).await.json();
    assert_eq!(empty["problems"][0]["component"], "top");
    assert_eq!(empty["problems"][0]["message"], "a value is needed");

    // Or start it and come back.
    let form = json!({"params": {"top": 2}, "format": "xlsx"});
    let started = post(&server, &key, &format!("/reports/{id}/runs"), form).await;
    assert_eq!(started.status, StatusCode::ACCEPTED);
    let path = format!("/runs/{}", text(&started.json()["id"]));
    let ended = async |path: &str| {
        for _ in 0..400 {
            let state = get(&server, &key, path).await.ok();
            if !matches!(state["status"].as_str(), Some("queued" | "running")) {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the run never ended");
    };
    assert_eq!(ended(&path).await["status"], "done");
    assert!(get(&server, &key, &format!("{path}/file")).await.bytes.starts_with(b"PK"));
    // The owner finds it among their own.
    assert_eq!(viewer.get("/runs").await.ok().as_array().unwrap().len(), 6);

    let failed = post(&server, &key, &format!("/reports/{id}/runs"), json!({})).await.json();
    let path = format!("/runs/{}", text(&failed["id"]));
    assert_eq!(ended(&path).await["status"], "failed");
    let reply = get(&server, &key, &format!("{path}/file")).await;
    reply.refused(StatusCode::UNPROCESSABLE_ENTITY, "the report has problems");
    let reply = get(&server, &key, "/reports/7/parameters").await;
    reply.refused(StatusCode::UNPROCESSABLE_ENTITY, "not a valid id");
}

#[tokio::test]
async fn a_key_only_runs_reports() {
    let server = Server::new("keys_scope").await;
    let admin = server.user("admin", Role::Admin, true).await;
    let other = server.user("other", Role::Viewer, false).await;
    let sales = folder(&admin, "Sales", &[(&other, "view")]).await;
    let form = json!({"parent_id": sales, "name": "Inside"});
    let inside = text(&admin.post("/folders", form).await.ok());
    let staff = folder(&admin, "Staff", &[]).await;
    let in_sales = published(&admin, &sales, report("A", json!([]))).await;
    let in_inside = published(&admin, &inside, report("B", json!([]))).await;
    let in_staff = published(&admin, &staff, report("C", json!([]))).await;
    let run = async |key: &str, id: &str| {
        post(&server, key, &format!("/reports/{id}/file"), json!({})).await.status
    };
    let (ok, missing) = (StatusCode::OK, StatusCode::NOT_FOUND);

    // Folders limit it, and nothing says that there is more.
    let limited = key(&admin, json!([sales])).await;
    assert_eq!(run(&limited, &in_sales).await, ok);
    assert_eq!(run(&limited, &in_inside).await, ok);
    assert_eq!(run(&limited, &in_staff).await, missing);
    for path in ["parameters", "runs", "file"] {
        let method = if path == "parameters" { "GET" } else { "POST" };
        let path = format!("/api/v1/reports/{in_staff}/{path}");
        assert_eq!(send(&server, Some(&limited), method, &path, "").await.status, missing);
    }
    let all = key(&admin, Value::Null).await;
    assert_eq!(run(&all, &in_staff).await, ok);

    // It does not see what its owner ran in the browser, or with another key.
    let of_browser = admin.post(&format!("/reports/{in_staff}/runs"), json!({})).await.ok();
    admin.wait(of_browser.clone()).await;
    let made = post(&server, &all, &format!("/reports/{in_staff}/file"), json!({})).await;
    let of_all = made.headers["niral-run"].to_str().unwrap();
    for id in [of_browser.as_str().unwrap(), of_all] {
        for path in [format!("/runs/{id}"), format!("/runs/{id}/file")] {
            assert_eq!(get(&server, &limited, &path).await.status, missing);
        }
        let cancel = post(&server, &limited, &format!("/runs/{id}/cancel"), json!({})).await;
        assert_eq!(cancel.status, missing);
    }
    assert_eq!(get(&server, &all, &format!("/runs/{of_all}")).await.status, ok);

    // It opens nothing else: not the app, not what AI tools use.
    sqlx::query("UPDATE ai_settings SET mcp_enabled = true").execute(&server.app.db).await.unwrap();
    let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string();
    let signed_out = StatusCode::UNAUTHORIZED;
    assert_eq!(send(&server, Some(&all), "POST", "/mcp", &ping).await.status, signed_out);
    for path in ["/api/me", "/api/folders", "/api/keys", "/api/runs", "/api/users"] {
        assert_eq!(send(&server, Some(&all), "GET", path, "").await.status, signed_out, "{path}");
    }
    for path in ["/reports", "/folders", "/me", &format!("/reports/{in_sales}")] {
        assert_eq!(get(&server, &all, path).await.status, missing, "{path}");
    }
    // And nothing else opens it: no session, no key for AI tools, no key at all.
    let path = format!("/v1/reports/{in_sales}/file");
    let session = admin.post(&path, json!({})).await;
    assert_eq!(session.headers[header::WWW_AUTHENTICATE], "Bearer");
    session.refused(signed_out, "send an API key that works");
    let form = json!({"name": "laptop", "days": 30});
    let of_ai = text(&admin.post("/ai/keys", form).await.ok());
    assert_eq!(send(&server, Some(&of_ai), "POST", "/mcp", &ping).await.status, ok);
    for key in [Some(of_ai.as_str()), Some("niral_run_x"), Some(""), None] {
        let reply = send(&server, key, "POST", &format!("/api{path}"), "").await;
        assert_eq!(reply.status, signed_out, "{key:?}");
    }

    // A key can do no more than its owner, whenever that changes.
    let form = json!({"name": "a", "days": 30, "folders": [staff]});
    assert_eq!(other.post("/keys", form).await.status, missing);
    let of_other = key(&other, json!([sales])).await;
    assert_eq!(run(&of_other, &in_inside).await, ok);
    assert_eq!(run(&of_other, &in_staff).await, missing);
    invite(&admin, &sales, "user", &other.id, Value::Null).await.ok();
    assert_eq!(run(&of_other, &in_inside).await, missing);
    // Only what is published.
    admin.put(&format!("/reports/{in_sales}/published"), json!({"version": null})).await.ok();
    assert_eq!(run(&all, &in_sales).await, missing);

    // When its folders are gone, it does not turn into a key for everything.
    let empty = folder(&admin, "Empty", &[]).await;
    let of_empty = key(&admin, json!([empty])).await;
    admin.call("DELETE", &format!("/folders/{empty}"), Value::Null).await.ok();
    assert_eq!(run(&of_empty, &in_staff).await, missing);
    assert_eq!(admin.get("/keys").await.ok()[0]["folders"], json!([]));
}

#[tokio::test]
async fn the_life_of_a_key() {
    let server = Server::new("keys_life").await;
    let mut admin = server.user("admin", Role::Admin, true).await;
    let viewer = server.user("vic", Role::Viewer, false).await;
    let sales = folder(&admin, "Sales", &[(&viewer, "view")]).await;
    let id = published(&admin, &sales, report("A", json!([]))).await;
    let path = format!("/reports/{id}/parameters");
    let status = async |key: &str| get(&server, key, &path).await.status;
    let (ok, over) = (StatusCode::OK, StatusCode::UNAUTHORIZED);

    for (form, message) in [
        (json!({"name": " ", "days": 30}), "a name needs"),
        (json!({"name": "a", "days": 0}), "1 to 365 days"),
        (json!({"name": "a", "days": 366}), "1 to 365 days"),
        (json!({"name": "a", "days": 1, "folders": []}), "choose 1 to 100 folders"),
    ] {
        viewer.post("/keys", form).await.refused(StatusCode::UNPROCESSABLE_ENTITY, message);
    }

    // People see and remove only their own, and nobody sees the key again.
    let secret = key(&viewer, json!([sales])).await;
    let listed = viewer.get("/keys").await.ok();
    assert_eq!((&listed[0]["name"], &listed[0]["folders"]), (&json!("robot"), &json!(["Sales"])));
    assert!(listed[0]["last_used_at"].is_null() && !listed.to_string().contains(&secret[10..]));
    assert_eq!(status(&secret).await, ok);
    assert!(!viewer.get("/keys").await.ok()[0]["last_used_at"].is_null());
    let one = format!("/keys/{}", text(&listed[0]["id"]));
    assert_eq!(admin.get("/keys").await.ok(), json!([]));
    let foreign = admin.call("DELETE", &one, Value::Null).await;
    assert_eq!(foreign.status, StatusCode::NOT_FOUND);
    // What it made stays with its owner.
    post(&server, &secret, &format!("/reports/{id}/file"), json!({})).await;
    viewer.call("DELETE", &one, Value::Null).await.ok();
    assert_eq!(status(&secret).await, over);
    assert_eq!(viewer.get("/runs").await.ok()[0]["status"], "done");

    let secret = key(&viewer, Value::Null).await;
    assert_eq!(viewer.get("/keys").await.ok()[0]["folders"], Value::Null);
    sqlx::query("UPDATE api_keys SET expires_at = now()").execute(&server.app.db).await.unwrap();
    assert_eq!(status(&secret).await, over);
    assert_eq!(viewer.get("/keys").await.ok(), json!([]));
    runs::clean_up(&server.app).await.unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM api_keys")
        .fetch_one(&server.app.db)
        .await
        .unwrap();
    assert_eq!(left, 0);

    // They end when the owner is turned off or changes the password, and do not come back.
    let secret = key(&viewer, Value::Null).await;
    for disabled in [true, false] {
        let form = json!({"display_name": "Vic", "role": "viewer", "can_write_code": false,
            "disabled": disabled});
        admin.put(&format!("/users/{}", viewer.id), form).await.ok();
        assert_eq!(status(&secret).await, over);
    }
    let secret = key(&admin, Value::Null).await;
    assert_eq!(status(&secret).await, ok);
    let form = json!({"current": PASSWORD, "new": "another password"});
    admin.put("/me/password", form).await.ok();
    assert_eq!(status(&secret).await, over);

    for _ in 0..20 {
        key(&admin, Value::Null).await;
    }
    let form = json!({"name": "a", "days": 1});
    let more = admin.post("/keys", form).await;
    more.refused(StatusCode::UNPROCESSABLE_ENTITY, "you have 20 keys");
    admin.sign_in("admin", "another password").await;
}

#[tokio::test]
async fn hanging_up_stops_the_report() {
    let server = Server::new("keys_stop").await;
    let admin = server.user("admin", Role::Admin, true).await;
    let sales = folder(&admin, "Sales", &[]).await;
    let connection = connection(&admin, &[]).await;
    let source =
        json!({"type": "query", "connection": connection, "sql": "SELECT pg_sleep(15)::text AS x"});
    let slow = report("Slow", json!([{"name": "slow", "source": source}]));
    let id = published(&admin, &sales, slow).await;
    let key = key(&admin, Value::Null).await;

    let path = format!("/reports/{id}/file");
    let waiting = post(&server, &key, &path, json!({}));
    let gave_up = tokio::time::timeout(Duration::from_secs(1), waiting).await;
    assert!(gave_up.is_err());
    let run = admin.get("/runs").await.ok()[0]["id"].clone();
    assert_eq!(admin.wait(run).await["status"], "cancelled");

    // One that was only started goes on until it is told to stop.
    let run = post(&server, &key, &format!("/reports/{id}/runs"), json!({})).await.ok();
    let path = format!("/runs/{}", text(&run["id"]));
    let early = get(&server, &key, &format!("{path}/file")).await;
    early.refused(StatusCode::CONFLICT, "not ready");
    let cancel = post(&server, &key, &format!("{path}/cancel"), json!({})).await;
    assert_eq!(cancel.status, StatusCode::NO_CONTENT);
    assert_eq!(admin.wait(run["id"].clone()).await["status"], "cancelled");
    let stopped = get(&server, &key, &format!("{path}/file")).await;
    stopped.refused(StatusCode::CONFLICT, "was stopped");
}

const SITE: &str = "https://portal.example.com";

/// What the browser of a visitor does with a link.
struct Visitor<'s> {
    server: &'s Server,
    page: String,
    token: String,
}

impl<'s> Visitor<'s> {
    fn new(server: &'s Server, made: &Value) -> Self {
        let url = text(&made["url"]);
        let (page, token) = url.strip_prefix(ORIGIN).unwrap().split_once('#').unwrap();
        Visitor { server, page: page.into(), token: token.into() }
    }

    async fn call(&self, method: &str, path: &str, body: Value) -> Reply {
        let request = Request::builder()
            .method(method)
            .uri(format!("/api/embed{path}"))
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", self.token))
            .body(Body::from(body.to_string()));
        let reply = self.server.router.clone().oneshot(request.unwrap()).await.unwrap();
        Reply {
            status: reply.status(),
            headers: reply.headers().clone(),
            bytes: reply.into_body().collect().await.unwrap().to_bytes().to_vec(),
        }
    }

    async fn get(&self, path: &str) -> Reply {
        self.call("GET", path, Value::Null).await
    }

    async fn run(&self, params: Value, format: &str) -> Value {
        let form = json!({"params": params, "format": format});
        let id = text(&self.call("POST", "/runs", form).await.ok());
        for _ in 0..400 {
            let state = self.get(&format!("/runs/{id}")).await.ok();
            if !matches!(state["status"].as_str(), Some("queued" | "running")) {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the run never ended");
    }

    async fn csv(&self, params: Value) -> String {
        let run = self.run(params, "csv").await;
        assert_eq!(run["status"], "done", "{run}");
        let file = self.get(&format!("/runs/{}/file", text(&run["id"]))).await;
        String::from_utf8(file.bytes).unwrap().replace("\r\n", " ").replace('\u{feff}', "")
    }

    /// The page and which websites may show it.
    async fn frame(&self) -> (StatusCode, String) {
        let reply = send(self.server, None, "GET", &self.page, "").await;
        let policy = reply.headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        let (_, ancestors) = policy.split_once("frame-ancestors ").unwrap();
        (reply.status, ancestors.to_owned())
    }
}

/// The orders of one customer, from an amount that anybody may choose.
fn of_customer(connection: &str) -> Value {
    let sql = "SELECT n AS id FROM generate_series(1, 9) n
        WHERE (:customer::int IS NULL OR n % 3 = :customer) AND n >= :least";
    let mut definition = orders(connection);
    definition["datasets"][0]["source"]["sql"] = json!(sql);
    definition["parameters"] = json!([
        {"name": "customer", "type": "integer", "label": "Customer"},
        {"name": "least", "type": "integer", "default": 1},
        {"name": "note", "type": "text", "default": "internal"},
    ]);
    definition
}

#[tokio::test]
async fn websites_show_a_report_to_their_visitors() {
    let server = Server::with("links_show", |config| {
        let web = config.data_dir.with_file_name("web");
        std::fs::create_dir_all(&web).unwrap();
        for page in ["index.html", "embed.html"] {
            std::fs::write(web.join(page), page).unwrap();
        }
        config.web_dir = Some(web);
    })
    .await;
    let admin = server.user("admin", Role::Admin, false).await;
    let robot = server.user("robot", Role::Viewer, false).await;
    let folder = folder(&admin, "Sales", &[(&robot, "view")]).await;
    let connection = connection(&admin, &[]).await;
    let id = published(&admin, &folder, of_customer(&connection)).await;
    let key = key(&robot, Value::Null).await;
    let links = format!("/reports/{id}/links");
    let link = async |params: Value, ask: Value| {
        let form = json!({"site": SITE, "params": params, "ask": ask});
        post(&server, &key, &links, form).await.ok()
    };

    let made = link(json!({"customer": 1}), json!(["least"])).await;
    assert_eq!(made["defaults"], json!(["note"]));
    let one = Visitor::new(&server, &made);
    let two = Visitor::new(&server, &link(json!({"customer": 2}), json!([])).await);

    // Only that website can put it into a frame, and nobody can do that with the rest of Niral.
    assert_eq!(one.frame().await, (StatusCode::OK, SITE.into()));
    let reply = send(&server, None, "GET", &one.page, "").await;
    assert_eq!(
        (&reply.bytes[..], &reply.headers["content-type"]),
        (&b"embed.html"[..], &"text/html; charset=utf-8".parse().unwrap())
    );
    for path in ["/", "/embed.html", "/embed/7", "/embed/00000000-0000-0000-0000-000000000000"] {
        let policy =
            send(&server, None, "GET", path, "").await.headers["content-security-policy"].clone();
        assert!(policy.to_str().unwrap().ends_with("frame-ancestors 'none'"), "{path}");
    }

    // Visitors get their own rows, and are asked only what the website wanted.
    let shown = one.get("").await.ok();
    assert_eq!(shown["name"], "Orders");
    let names: Vec<_> = shown["prompts"].as_array().unwrap().iter().map(|p| &p["name"]).collect();
    assert_eq!(names, ["least"]);
    assert!(!shown.to_string().contains("customer"));
    assert_eq!(one.csv(json!({})).await, "1 4 7 ");
    assert_eq!(one.csv(json!({"least": 4})).await, "4 7 ");
    assert_eq!(two.get("").await.ok()["prompts"], json!([]));
    assert_eq!(two.csv(json!({})).await, "2 5 8 ");
    let pdf = one.run(json!({}), "pdf").await;
    assert_eq!(pdf["pages"], 1);

    // They cannot change that, not even with an empty value.
    let invalid = StatusCode::UNPROCESSABLE_ENTITY;
    for (visitor, params, message) in [
        (&one, json!({"customer": 2}), "\"customer\" cannot be chosen here"),
        (&one, json!({"customer": null}), "\"customer\" cannot be chosen here"),
        (&one, json!({"note": "x"}), "\"note\" cannot be chosen here"),
        (&two, json!({"least": 1}), "\"least\" cannot be chosen here"),
    ] {
        visitor.call("POST", "/runs", json!({"params": params})).await.refused(invalid, message);
    }

    // They see no other runs: not of another visitor, nor of people here. Nor do people here find
    // those of visitors, but the program does.
    let run = text(&pdf["id"]);
    let of_robot = robot.post(&format!("/reports/{id}/runs"), json!({"params": {}})).await.ok();
    robot.wait(of_robot.clone()).await;
    for other in [&run, of_robot.as_str().unwrap()] {
        for (method, end) in [("GET", ""), ("GET", "/file"), ("POST", "/cancel")] {
            let reply = two.call(method, &format!("/runs/{other}{end}"), json!({})).await;
            assert_eq!(reply.status, StatusCode::NOT_FOUND, "{method} {end}");
        }
    }
    assert_eq!(robot.get("/runs").await.ok().as_array().unwrap().len(), 1);
    assert_eq!(get(&server, &key, &format!("/runs/{run}")).await.ok()["status"], "done");

    // The link opens nothing else, and nothing else opens it.
    for path in ["/api/me", "/api/runs", &format!("/api/reports/{id}/prompts")] {
        let reply = send(&server, Some(&one.token), "GET", path, "").await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{path}");
    }
    let reply = send(&server, Some(&one.token), "POST", &format!("/api/v1{links}"), "{}").await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    for token in [Some(key.as_str()), Some(""), None] {
        let reply = send(&server, token, "GET", "/api/embed", "").await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(robot.get("/embed").await.status, StatusCode::UNAUTHORIZED);

    // It ends when it should, and with the rights of the key. An expired one still has its page.
    let sql =
        "UPDATE runs SET expires_at = 'infinity' WHERE expires_at > now() + interval '1 hour'";
    let late = sqlx::query(sql).execute(&server.app.db).await.unwrap();
    assert_eq!(late.rows_affected(), 0, "files are kept no longer than the link");
    sqlx::query("UPDATE links SET runs_left = 0").execute(&server.app.db).await.unwrap();
    let reply = one.call("POST", "/runs", json!({})).await;
    reply.refused(StatusCode::TOO_MANY_REQUESTS, "run too often");
    invite(&admin, &folder, "user", &robot.id, Value::Null).await.ok();
    assert_eq!(one.get(&format!("/runs/{run}/file")).await.status, StatusCode::NOT_FOUND);
    invite(&admin, &folder, "user", &robot.id, json!("view")).await.ok();
    assert_eq!(one.get(&format!("/runs/{run}/file")).await.status, StatusCode::OK);
    sqlx::query("UPDATE links SET expires_at = now()").execute(&server.app.db).await.unwrap();
    for path in ["", &format!("/runs/{run}/file")] {
        assert_eq!(one.get(path).await.status, StatusCode::UNAUTHORIZED);
    }
    runs::clean_up(&server.app).await.unwrap();
    assert_eq!(one.frame().await.1, SITE);

    let last = Visitor::new(&server, &link(json!({"customer": 1}), json!([])).await);
    assert_eq!(last.get("").await.status, StatusCode::OK);
    let of_key = robot.get("/keys").await.ok()[0]["id"].clone();
    robot.call("DELETE", &format!("/keys/{}", text(&of_key)), Value::Null).await.ok();
    assert_eq!(last.get("").await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(last.frame().await.1, "'none'");
    // Without the key they are still not among the runs of its owner.
    assert_eq!(robot.get("/runs").await.ok().as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_link_shows_no_more_than_it_was_made_for() {
    let server = Server::new("links_wrong").await;
    let admin = server.user("admin", Role::Admin, true).await;
    let sales = folder(&admin, "Sales", &[]).await;
    let staff = folder(&admin, "Staff", &[]).await;
    let connection = connection(&admin, &[]).await;
    let mut definition = of_customer(&connection);
    definition["parameters"][1] =
        json!({"name": "least", "type": "integer", "required": true, "label": "Least"});
    let id = published(&admin, &sales, definition.clone()).await;
    let secret = published(&admin, &staff, report("C", json!([]))).await;
    let key = key(&admin, json!([sales])).await;
    let make = async |id: &str, change: Value| {
        let mut form = json!({"site": SITE, "params": {"customer": 1}, "ask": ["least"]});
        form.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
        post(&server, &key, &format!("/reports/{id}/links"), form).await
    };

    // The website hears about every mistake that would show too much.
    for (change, message) in [
        (json!({"site": "https://*.example.com"}), "site must be the address"),
        (json!({"minutes": 0}), "1 to 1440 minutes"),
        (json!({"minutes": 1441}), "1 to 1440 minutes"),
        (json!({"parms": {}}), "unknown field `parms`"),
        (json!({"theme": "green"}), "unknown variant `green`"),
        (json!({"params": {"customer": null}}), "the value of \"customer\" is empty"),
        (json!({"params": {"customer": ""}}), "the value of \"customer\" is empty"),
        (json!({"params": {"customer": []}}), "the value of \"customer\" is empty"),
        (json!({"ask": ["customer"]}), "both in params and in ask"),
        (json!({"ask": ["least", "costumer"]}), "no parameter \"costumer\""),
        (json!({"params": {"costumer": 1}}), "the report has problems"),
        (json!({"params": {"customer": "all"}}), "the report has problems"),
        // Neither given nor asked for, and there is no default.
        (json!({"ask": []}), "the report has problems"),
    ] {
        make(&id, change).await.refused(StatusCode::UNPROCESSABLE_ENTITY, message);
    }
    assert_eq!(make(&secret, json!({"params": {}, "ask": []})).await.status, StatusCode::NOT_FOUND);
    let made = make(&id, json!({"theme": "dark", "minutes": 5})).await.ok();
    assert!(text(&made["url"]).contains("?theme=dark#"));

    // Visitors can correct what they typed.
    let visitor = Visitor::new(&server, &made);
    let failed = visitor.run(json!({"least": "many"}), "pdf").await;
    assert_eq!(failed["problems"][0]["component"], "least");
    assert_eq!(visitor.csv(json!({"least": 2})).await, "4 7 ");

    // What went wrong inside is for the people of the website, and only the number for visitors.
    let publish = async |definition: &Value, version: i32| {
        let form = json!({"definition": definition, "base_version": version - 1});
        admin.put(&format!("/reports/{id}"), form).await.ok();
        admin.put(&format!("/reports/{id}/published"), json!({"version": version})).await.ok();
    };
    definition["datasets"][0]["source"]["sql"] = json!("SELECT n AS id FROM secret_table n");
    publish(&definition, 2).await;
    let failed = visitor.run(json!({"least": 2}), "pdf").await;
    let number = text(&failed["id"]);
    assert_eq!(failed["status"], "failed");
    assert!(text(&failed["error"]).contains(&number));
    let file = visitor.get(&format!("/runs/{number}/file")).await;
    for told in [failed.to_string(), String::from_utf8(file.bytes).unwrap()] {
        assert!(!told.contains("secret_table"), "{told}");
    }
    let known = get(&server, &key, &format!("/runs/{number}")).await.ok();
    assert!(text(&known["error"]).contains("secret_table"));

    // When a parameter gets another name, nobody sees everything instead.
    definition["parameters"][0]["name"] = json!("client");
    definition["datasets"][0]["source"]["sql"] = json!("SELECT 1 AS id");
    publish(&definition, 3).await;
    let failed = visitor.run(json!({"least": 2}), "pdf").await;
    assert_eq!((&failed["status"], &failed["problems"]), (&json!("failed"), &json!([])));

    // A choice that comes from a broken dataset does not explain itself to visitors either.
    definition["parameters"][0]["name"] = json!("customer");
    definition["parameters"][1]["options"] =
        json!({"from": "dataset", "dataset": "orders", "value": "id", "label": "id"});
    definition["datasets"][0]["source"]["sql"] = json!("SELECT 1 AS id FROM secret_table");
    publish(&definition, 4).await;
    let reply = visitor.get("").await;
    assert!(!String::from_utf8_lossy(&reply.bytes).contains("secret_table"));
    reply.refused(StatusCode::UNPROCESSABLE_ENTITY, "cannot be shown at the moment");
    admin.put(&format!("/reports/{id}/published"), json!({"version": null})).await.ok();
    assert_eq!(visitor.get("").await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn visitors_choose_among_their_own() {
    let server = Server::new("links_choices").await;
    let admin = server.user("admin", Role::Admin, true).await;
    let robot = server.user("robot", Role::Viewer, false).await;
    let sales = folder(&admin, "Sales", &[(&robot, "view")]).await;
    let connection = connection(&admin, &[]).await;
    let query = |name: &str, sql: &str| {
        json!({"name": name,
        "source": {"type": "query", "connection": connection, "sql": sql}})
    };
    let mut definition = of_customer(&connection);
    let own = "SELECT n AS id FROM generate_series(1, 9) n WHERE n % 3 = :customer";
    definition["datasets"].as_array_mut().unwrap().push(query("own", own));
    definition["parameters"] = json!([
        {"name": "customer", "type": "integer", "required": true, "hidden": true},
        {"name": "least", "type": "integer", "required": true,
         "default_from": {"dataset": "own", "value": "id"},
         "options": {"from": "dataset", "dataset": "own", "value": "id", "label": "id"}},
        {"name": "note", "type": "text", "default": "x",
         "options": {"from": "dataset", "dataset": "missing", "value": "id", "label": "id"}},
    ]);
    let id = published(&admin, &sales, definition.clone()).await;
    let path = format!("/reports/{id}/links");
    let form =
        |customer: i32| json!({"site": SITE, "params": {"customer": customer}, "ask": ["least"]});
    let invalid = StatusCode::UNPROCESSABLE_ENTITY;

    // Only somebody who can change the report decides about what is hidden.
    let of_robot = key(&robot, Value::Null).await;
    let reply = post(&server, &of_robot, &path, form(1)).await;
    assert_eq!(
        (reply.status, &reply.json()["problems"][0]["component"]),
        (invalid, &json!("customer"))
    );
    let file = format!("/reports/{id}/file");
    let reply = post(&server, &of_robot, &file, json!({"params": {"customer": 1}})).await;
    assert_eq!(reply.status, invalid);
    let of_admin = key(&admin, Value::Null).await;
    let ask = json!({"site": SITE, "params": {}, "ask": ["customer"]});
    post(&server, &of_admin, &path, ask).await.refused(invalid, "nobody can be asked");

    let made = post(&server, &of_admin, &path, form(1)).await.ok();
    let visitor = Visitor::new(&server, &made);
    let shown = visitor.get("").await.ok();
    let values = |prompts: &Value| -> Vec<i64> {
        let options = prompts[0]["options"].as_array().unwrap();
        options.iter().map(|o| o["value"].as_i64().unwrap()).collect()
    };
    assert_eq!(values(&shown["prompts"]), [1, 4, 7]);
    assert_eq!(
        (&shown["prompts"][0]["default"], &shown["prompts"][0]["needs"]),
        (&json!(1), &json!([]))
    );
    assert!(!shown.to_string().contains("customer"), "{shown}");
    let again = visitor.call("POST", "/prompts", json!({"params": {"least": 4}})).await.ok();
    assert_eq!(values(&again), [1, 4, 7]);
    let reply = visitor.call("POST", "/prompts", json!({"params": {"customer": 2}})).await;
    reply.refused(invalid, "\"customer\" cannot be chosen here");

    // With nothing wrong in the report, they get their rows and no others.
    definition["parameters"][2]["options"] = Value::Null;
    let form = json!({"definition": definition, "base_version": 1});
    admin.put(&format!("/reports/{id}"), form).await.ok();
    admin.put(&format!("/reports/{id}/published"), json!({"version": 2})).await.ok();
    assert_eq!(visitor.csv(json!({"least": 4})).await, "4 7 ");
    assert_eq!(visitor.csv(json!({})).await, "1 4 7 ");
    let failed = visitor.run(json!({"least": 2}), "csv").await;
    assert_eq!(failed["status"], "failed");

    // What becomes hidden later is not for visitors with an older link.
    definition["parameters"][1]["hidden"] = json!(true);
    let form = json!({"definition": definition, "base_version": 2});
    admin.put(&format!("/reports/{id}"), form).await.ok();
    admin.put(&format!("/reports/{id}/published"), json!({"version": 3})).await.ok();
    assert_eq!(visitor.get("").await.ok()["prompts"], json!([]));
    let reply = visitor.call("POST", "/runs", json!({"params": {"least": 4}})).await;
    reply.refused(invalid, "cannot be chosen here");

    // Programs can ask what goes with a value too.
    let path = format!("/reports/{id}/parameters");
    let of_two = post(&server, &of_admin, &path, json!({"params": {"customer": 2}})).await.ok();
    assert_eq!(of_two[1]["default"], 2);
    let wrong = post(&server, &of_admin, &path, json!({"parms": {}})).await;
    wrong.refused(invalid, "unknown field `parms`");
}

#[tokio::test]
async fn visitors_wait_their_turn() {
    let server = Server::new("links_busy").await;
    let admin = server.user("admin", Role::Admin, true).await;
    let sales = folder(&admin, "Sales", &[]).await;
    let connection = connection(&admin, &[]).await;
    let source =
        json!({"type": "query", "connection": connection, "sql": "SELECT pg_sleep(15)::text AS x"});
    let slow = report("Slow", json!([{"name": "slow", "source": source}]));
    let id = published(&admin, &sales, slow).await;
    let key = key(&admin, Value::Null).await;
    let link = async || {
        let path = format!("/reports/{id}/links");
        Visitor::new(&server, &post(&server, &key, &path, json!({"site": SITE})).await.ok())
    };
    let start = async |v: &Visitor<'_>| v.call("POST", "/runs", json!({})).await;

    let (one, two) = (link().await, link().await);
    let mut started = Vec::new();
    for _ in 0..3 {
        started.push(text(&start(&one).await.ok()));
    }
    start(&one).await.refused(StatusCode::TOO_MANY_REQUESTS, "other reports");
    // One visitor does not use up what others may do, nor what the owner of the key may.
    let other = text(&start(&two).await.ok());
    let own = admin.post(&format!("/reports/{id}/runs"), json!({})).await.ok();
    for run in started {
        one.call("POST", &format!("/runs/{run}/cancel"), json!({})).await.ok();
    }
    two.call("POST", &format!("/runs/{other}/cancel"), json!({})).await.ok();
    admin.post(&format!("/runs/{}/cancel", text(&own)), json!({})).await.ok();
    assert_eq!(admin.wait(own).await["status"], "cancelled");
}
