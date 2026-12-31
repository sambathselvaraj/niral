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
