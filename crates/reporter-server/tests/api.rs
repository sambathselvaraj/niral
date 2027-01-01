//! Drives the real router against PostgreSQL from `docker compose up -d`. Each test gets a
//! database of its own.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::*;
use reporter_server::auth::Role;
use reporter_server::runs;
use serde_json::{Value, json};
use std::time::Duration;
use tower::ServiceExt;

#[tokio::test]
async fn sessions() {
    let server = Server::new("sessions").await;
    let reply = server.stranger().get("/health").await;
    assert_eq!(reply.headers[header::CACHE_CONTROL], "no-cache");
    assert!(reply.headers.contains_key(header::CONTENT_SECURITY_POLICY));
    let mut anna = server.user("Anna", Role::Viewer, false).await;
    let me = anna.get("/me").await.ok();
    assert_eq!((&me["username"], &me["role"]), (&json!("Anna"), &json!("viewer")));
    assert!(me.get("password_hash").is_none());

    // The cookie is not readable by scripts, and usernames ignore case.
    let form = json!({"username": "aNNa", "password": PASSWORD});
    let reply = anna.post("/session", form).await;
    let cookie = reply.headers[header::SET_COOKIE].to_str().unwrap().to_owned();
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"), "{cookie}");
    assert!(!cookie.contains("Secure"));

    // Requests from other sites, or with no origin at all, change nothing.
    for origin in [Some("http://evil.test"), None] {
        let mut request = Request::delete("/api/session").header(header::COOKIE, "x=y");
        if let Some(origin) = origin {
            request = request.header(header::ORIGIN, origin);
        }
        let reply = server.router.clone().oneshot(request.body(Body::empty()).unwrap()).await;
        assert_eq!(reply.unwrap().status(), StatusCode::FORBIDDEN);
    }

    // Changing the password ends every other session.
    let mut other = server.stranger();
    other.sign_in("anna", PASSWORD).await;
    let change = |current: &str, new: &str| json!({"current": current, "new": new});
    let wrong = anna.put("/me/password", change("nope", "another long one")).await;
    wrong.refused(StatusCode::UNPROCESSABLE_ENTITY, "current password is wrong");
    let short = anna.put("/me/password", change(PASSWORD, "short")).await;
    short.refused(StatusCode::UNPROCESSABLE_ENTITY, "at least 10");
    anna.put("/me/password", change(PASSWORD, "another long one")).await.ok();
    assert_eq!(anna.get("/me").await.status, StatusCode::OK);
    assert_eq!(other.get("/me").await.status, StatusCode::UNAUTHORIZED);

    let old = anna.cookie.clone();
    anna.call("DELETE", "/session", Value::Null).await.ok();
    anna.cookie = old;
    assert_eq!(anna.get("/me").await.status, StatusCode::UNAUTHORIZED);

    // An unknown user and a wrong password look the same, and guessing is limited.
    let mut guess = server.stranger();
    for name in ["anna", "nobody"] {
        for _ in 0..10 {
            assert_eq!(guess.sign_in(name, "wrong").await, StatusCode::UNPROCESSABLE_ENTITY);
        }
        assert_eq!(guess.sign_in(name, "wrong").await, StatusCode::TOO_MANY_REQUESTS);
    }
    assert_eq!(guess.sign_in("anna", "another long one").await, StatusCode::TOO_MANY_REQUESTS);

    // Guesses at the same moment count too.
    server.user("carl", Role::Viewer, false).await;
    let guesses: Vec<_> = (0..60)
        .map(|_| {
            let mut guess = server.stranger();
            tokio::spawn(async move { guess.sign_in("carl", "wrong").await })
        })
        .collect();
    let mut checked = 0;
    for guess in guesses {
        checked += usize::from(guess.await.unwrap() == StatusCode::UNPROCESSABLE_ENTITY);
    }
    assert_eq!(checked, 10);
}

#[tokio::test]
async fn accounts() {
    let server = Server::new("accounts").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let bob = server.user("bob", Role::Designer, true).await;
    let same =
        json!({"username": "BOB", "display_name": "", "password": PASSWORD, "role": "viewer"});
    admin.post("/users", same).await.refused(StatusCode::CONFLICT, "already in use");

    let update = |role: &str, disabled: bool| json!({"display_name": "B", "role": role, "can_write_code": false, "disabled": disabled});
    let path = format!("/users/{}", bob.id);
    admin.put(&path, update("viewer", false)).await.ok();
    assert_eq!(bob.get("/me").await.ok()["role"], "viewer");
    admin.put(&path, update("viewer", true)).await.ok();
    assert_eq!(bob.get("/me").await.status, StatusCode::UNAUTHORIZED);
    let itself = admin.put(&format!("/users/{}", admin.id), update("viewer", false)).await;
    itself.refused(StatusCode::UNPROCESSABLE_ENTITY, "your own admin access");
}

/// Every endpoint, for every kind of user.
#[tokio::test]
async fn permissions() {
    let server = Server::new("permissions").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let coder = server.user("coder", Role::Designer, true).await;
    let designer = server.user("designer", Role::Designer, false).await;
    let viewer = server.user("viewer", Role::Viewer, false).await;
    let outsider = server.user("outsider", Role::Designer, true).await;
    let stranger = server.stranger();
    // The viewer is granted `manage` by mistake, which must not matter.
    let grants = [(&coder, "manage"), (&designer, "edit"), (&viewer, "manage")];
    let folder = folder(&admin, "Sales", &grants).await;
    let connection = connection(&admin, &[&coder]).await;
    let manual = json!({"name": "d", "source": {"type": "manual",
        "columns": [{"name": "a", "type": "integer"}], "rows": [[1]]}});
    let query = json!({"name": "q", "source": {"type": "query", "connection": connection, "sql": "SELECT 1 AS a"}});
    let plain = report("Plain", json!([manual]));
    let coded = report("Coded", json!([query]));

    let id =
        text(&coder.post("/reports", json!({"folder_id": folder, "definition": plain})).await.ok());
    coder.put(&format!("/reports/{id}/published"), json!({"version": 1})).await.ok();
    let hidden = report("Hidden", json!([]));
    let draft = text(
        &coder.post("/reports", json!({"folder_id": folder, "definition": hidden})).await.ok(),
    );
    let file = text(&coder.upload(&folder, "a.csv", b"a\n1").await.ok());
    let shared = text(
        &coder.post("/datasets", json!({"folder_id": folder, "definition": query})).await.ok(),
    );

    // Columns: stranger, viewer, outsider (another folder), designer, coder, admin.
    // 0 marks success. Destructive rows use an id that does not exist where possible.
    let none = "00000000-0000-4000-8000-000000000000";
    let user =
        json!({"display_name": "x", "role": "viewer", "can_write_code": false, "disabled": false});
    let settings =
        json!({"name": "main", "settings": postgres_settings(), "password": db_password()});
    // Allowed for those who get 422, as this server cannot send email.
    let daily = json!({"timing": {"on": {"every": "day"}, "time": "07:00", "time_zone": "UTC"},
                       "format": "pdf", "recipients": ["a@example.com"]});
    let ai = json!({"mcp_enabled": true, "mcp_rows": false, "assistant_enabled": false,
                    "assistant_rows": false, "provider": null, "revision": none});
    let cases: Vec<(&str, String, Value, [u16; 6])> = vec![
        ("GET", "/me".into(), json!(null), [401, 0, 0, 0, 0, 0]),
        ("GET", "/fonts".into(), json!(null), [401, 0, 0, 0, 0, 0]),
        (
            "GET",
            format!("/connections/{connection}/tables"),
            json!(null),
            [401, 403, 403, 403, 0, 0],
        ),
        (
            "GET",
            format!("/connections/{connection}/table?schema=pg_catalog&name=pg_class"),
            json!(null),
            [401, 403, 403, 403, 0, 0],
        ),
        ("GET", "/users".into(), json!(null), [401, 403, 403, 403, 403, 0]),
        // Everything for AI is turned off here.
        ("GET", "/ai".into(), json!(null), [401, 0, 0, 0, 0, 0]),
        ("GET", "/ai/settings".into(), json!(null), [401, 403, 403, 403, 403, 0]),
        ("PUT", "/ai/settings".into(), ai, [401, 403, 403, 403, 403, 409]),
        ("GET", "/ai/access".into(), json!(null), [401, 0, 0, 0, 0, 0]),
        ("DELETE", format!("/ai/access/{none}"), json!(null), [401, 404, 404, 404, 404, 404]),
        (
            "POST",
            "/ai/keys".into(),
            json!({"name": "x", "days": 1}),
            [401, 403, 422, 422, 422, 422],
        ),
        (
            "POST",
            "/ai/chat".into(),
            json!({"folder_id": folder, "definition": hidden, "text": "x"}),
            [401, 403, 422, 422, 422, 422],
        ),
        (
            "POST",
            "/users".into(),
            json!({"username": "", "display_name": "", "password": "", "role": "admin"}),
            [401, 403, 403, 403, 403, 422],
        ),
        ("PUT", format!("/users/{none}"), user, [401, 403, 403, 403, 403, 404]),
        ("GET", "/folders".into(), json!(null), [401, 0, 0, 0, 0, 0]),
        (
            "POST",
            "/folders".into(),
            json!({"parent_id": null, "name": ""}),
            [401, 403, 403, 403, 403, 422],
        ),
        (
            "POST",
            "/folders".into(),
            json!({"parent_id": folder, "name": ""}),
            [401, 403, 404, 422, 422, 422],
        ),
        ("GET", format!("/folders/{folder}"), json!(null), [401, 0, 404, 0, 0, 0]),
        ("PUT", format!("/folders/{folder}"), json!({"name": "Sales"}), [401, 403, 404, 0, 0, 0]),
        ("DELETE", format!("/folders/{folder}"), json!(null), [401, 403, 404, 409, 409, 409]),
        ("GET", format!("/folders/{folder}/grants"), json!(null), [401, 403, 404, 403, 0, 0]),
        ("POST", format!("/folders/{folder}/grants"), json!([]), [401, 403, 404, 403, 0, 0]),
        ("GET", "/groups".into(), json!(null), [401, 403, 403, 403, 403, 0]),
        (
            "POST",
            "/groups".into(),
            json!({"name": "", "members": []}),
            [401, 403, 403, 403, 403, 422],
        ),
        (
            "PUT",
            format!("/groups/{none}"),
            json!({"name": "x", "members": []}),
            [401, 403, 403, 403, 403, 404],
        ),
        ("DELETE", format!("/groups/{none}"), json!(null), [401, 403, 403, 403, 403, 404]),
        ("GET", "/connections".into(), json!(null), [401, 0, 0, 0, 0, 0]),
        ("POST", "/connections".into(), settings.clone(), [401, 403, 403, 403, 403, 409]),
        ("PUT", format!("/connections/{connection}"), settings, [401, 403, 403, 403, 403, 0]),
        (
            "DELETE",
            format!("/connections/{connection}"),
            json!(null),
            [401, 403, 403, 403, 403, 409],
        ),
        (
            "POST",
            format!("/connections/{connection}/test"),
            json!(null),
            [401, 403, 403, 403, 403, 0],
        ),
        (
            "GET",
            format!("/connections/{connection}/grants"),
            json!(null),
            [401, 403, 403, 403, 403, 0],
        ),
        (
            "PUT",
            format!("/connections/{none}/grants"),
            json!({"users": [], "groups": []}),
            [401, 403, 403, 403, 403, 0],
        ),
        ("GET", format!("/files/{file}"), json!(null), [401, 404, 404, 0, 0, 0]),
        ("DELETE", format!("/files/{none}"), json!(null), [401, 404, 404, 404, 404, 404]),
        (
            "POST",
            "/datasets".into(),
            json!({"folder_id": folder, "definition": query}),
            [401, 403, 404, 403, 409, 409],
        ),
        ("GET", format!("/datasets/{shared}"), json!(null), [401, 403, 404, 0, 0, 0]),
        ("GET", format!("/datasets/{shared}/parameters"), json!(null), [401, 0, 404, 0, 0, 0]),
        ("PUT", format!("/datasets/{shared}"), query.clone(), [401, 403, 404, 0, 0, 0]),
        ("DELETE", format!("/datasets/{none}"), json!(null), [401, 404, 404, 404, 404, 404]),
        (
            "POST",
            "/reports".into(),
            json!({"folder_id": folder, "definition": plain}),
            [401, 403, 404, 409, 409, 409],
        ),
        (
            "POST",
            "/reports".into(),
            json!({"folder_id": folder, "definition": report("Plain", json!([query]))}),
            [401, 403, 404, 403, 409, 409],
        ),
        ("GET", format!("/reports/{id}"), json!(null), [401, 403, 404, 0, 0, 0]),
        (
            "PUT",
            format!("/reports/{id}"),
            json!({"base_version": 99, "definition": plain}),
            [401, 403, 404, 404, 404, 404],
        ),
        ("GET", format!("/reports/{id}/versions"), json!(null), [401, 403, 404, 0, 0, 0]),
        (
            "PUT",
            format!("/reports/{id}/published"),
            json!({"version": 1}),
            [401, 403, 404, 403, 0, 0],
        ),
        ("DELETE", format!("/reports/{none}"), json!(null), [401, 404, 404, 404, 404, 404]),
        ("GET", format!("/reports/{id}/prompts"), json!(null), [401, 0, 404, 0, 0, 0]),
        ("GET", format!("/reports/{draft}/prompts"), json!(null), [401, 404, 404, 404, 404, 404]),
        ("GET", format!("/reports/{id}/outline"), json!(null), [401, 0, 404, 0, 0, 0]),
        ("GET", format!("/reports/{draft}/outline"), json!(null), [401, 404, 404, 404, 404, 404]),
        ("POST", format!("/reports/{id}/runs"), json!({}), [401, 0, 404, 0, 0, 0]),
        ("POST", format!("/reports/{draft}/runs"), json!({}), [401, 404, 404, 404, 404, 404]),
        ("POST", "/draft/check".into(), plain.clone(), [401, 403, 0, 0, 0, 0]),
        ("POST", "/draft/prompts".into(), json!({"definition": plain}), [401, 403, 0, 0, 0, 0]),
        ("POST", "/draft/prompts".into(), json!({"definition": coded}), [401, 403, 403, 403, 0, 0]),
        ("POST", "/draft/outline".into(), json!({"definition": plain}), [401, 403, 0, 0, 0, 0]),
        ("POST", "/draft/outline".into(), json!({"definition": coded}), [401, 403, 403, 403, 0, 0]),
        (
            "POST",
            "/draft/data".into(),
            json!({"definition": coded, "dataset": "q"}),
            [401, 403, 403, 403, 0, 0],
        ),
        ("POST", "/draft/runs".into(), json!({"definition": plain}), [401, 403, 0, 0, 0, 0]),
        ("POST", "/draft/runs".into(), json!({"definition": coded}), [401, 403, 403, 403, 0, 0]),
        (
            "POST",
            "/draft/runs".into(),
            json!({"definition": plain, "report_id": id}),
            [401, 403, 404, 0, 0, 0],
        ),
        ("POST", "/draft/script".into(), plain.clone(), [401, 403, 0, 0, 0, 0]),
        (
            "POST",
            "/draft/design".into(),
            json!({"definition": coded}),
            [401, 403, 403, 403, 422, 422],
        ),
        ("GET", "/runs".into(), json!(null), [401, 0, 0, 0, 0, 0]),
        ("GET", format!("/runs/{none}"), json!(null), [401, 404, 404, 404, 404, 404]),
        ("POST", format!("/runs/{none}/cancel"), json!(null), [401, 404, 404, 404, 404, 404]),
        ("GET", format!("/runs/{none}/file"), json!(null), [401, 404, 404, 404, 404, 404]),
        ("GET", "/mail".into(), json!(null), [401, 0, 0, 0, 0, 0]),
        ("GET", "/mail/settings".into(), json!(null), [401, 403, 403, 403, 403, 0]),
        (
            "PUT",
            "/mail/settings".into(),
            json!({"enabled": false, "server": null, "revision": none}),
            [401, 403, 403, 403, 403, 409],
        ),
        ("GET", "/schedules".into(), json!(null), [401, 0, 0, 0, 0, 0]),
        ("POST", format!("/reports/{id}/schedules"), daily.clone(), [401, 403, 404, 422, 422, 422]),
        ("PUT", format!("/schedules/{none}"), daily.clone(), [401, 404, 404, 404, 404, 404]),
        ("PUT", format!("/schedules/{none}/enabled"), json!(true), [401, 404, 404, 404, 404, 404]),
        ("POST", format!("/schedules/{none}/send"), json!(null), [401, 422, 422, 422, 422, 422]),
        ("DELETE", format!("/schedules/{none}"), json!(null), [401, 404, 404, 404, 404, 404]),
        ("GET", "/nonsense".into(), json!(null), [404, 404, 404, 404, 404, 404]),
    ];
    let clients = [
        ("stranger", &stranger),
        ("viewer", &viewer),
        ("outsider", &outsider),
        ("designer", &designer),
        ("coder", &coder),
        ("admin", &admin),
    ];
    let mut wrong = Vec::new();
    for (method, path, body, expected) in cases {
        for ((who, client), expected) in clients.iter().zip(expected) {
            let mut reply = client.call(method, &path, body.clone()).await;
            for _ in 0..200 {
                // Earlier runs of this user may still be going.
                if reply.status != StatusCode::TOO_MANY_REQUESTS {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
                reply = client.call(method, &path, body.clone()).await;
            }
            let got = if reply.status.is_success() { 0 } else { reply.status.as_u16() };
            if got != expected {
                let text = String::from_utf8_lossy(&reply.bytes).into_owned();
                wrong.push(format!("{method} {path} as {who}: {got}, not {expected}: {text}"));
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));

    // Uploading needs `edit`, and viewers see only what is published.
    for (client, expected) in [(&viewer, 403), (&outsider, 404), (&stranger, 401)] {
        assert_eq!(client.upload(&folder, "b.csv", b"b").await.status.as_u16(), expected);
    }
    let seen = viewer.get(&format!("/folders/{folder}")).await.ok();
    assert_eq!(seen["reports"].as_array().unwrap().len(), 1);
    assert_eq!((&seen["files"], &seen["datasets"]), (&json!([]), &json!([])));
    assert_eq!(outsider.get("/folders").await.ok(), json!([]));
    assert_eq!(outsider.get("/connections").await.ok(), json!([]));
    // Only admins see where a connection leads.
    assert_eq!(coder.get("/connections").await.ok()[0]["settings"], json!(null));
}

#[tokio::test]
async fn groups() {
    let server = Server::new("groups").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let lead = server.user("lead", Role::Designer, false).await;
    let helper = server.user("helper", Role::Designer, false).await;
    let viewer = server.user("viewer", Role::Viewer, false).await;
    let top = folder(&admin, "Sales", &[(&lead, "manage")]).await;
    let inner = text(&admin.post("/folders", json!({"parent_id": top, "name": "2026"})).await.ok());
    let north = group(&admin, "North", &[&helper, &viewer]).await;
    let taken = admin.post("/groups", json!({"name": "north", "members": []})).await;
    taken.refused(StatusCode::CONFLICT, "already in use");

    let access = async |who: &Client, folder: &str| {
        let folders = who.get("/folders").await.ok();
        let mut folders = folders.as_array().unwrap().iter();
        folders.find(|f| f["id"] == folder).map_or(json!(null), |f| f["access"].clone())
    };
    // Whoever manages a folder invites others, also to the folders inside.
    assert_eq!(access(&helper, &top).await, json!(null));
    invite(&lead, &top, "group", &north, json!("edit")).await.ok();
    assert_eq!(access(&helper, &inner).await, "edit");
    assert_eq!(access(&viewer, &inner).await, "view");
    let refused = invite(&helper, &top, "user", &helper.id, json!("manage")).await;
    refused.refused(StatusCode::FORBIDDEN, "who manage this folder");
    // The strongest one counts, whichever way it was given.
    invite(&lead, &inner, "user", &helper.id, json!("view")).await.ok();
    assert_eq!(access(&helper, &inner).await, "edit");
    invite(&lead, &inner, "group", &north, json!("manage")).await.ok();
    assert_eq!(access(&helper, &inner).await, "manage");
    assert_eq!(access(&viewer, &inner).await, "view");
    assert_eq!(access(&helper, &top).await, "edit");
    let wrong = invite(&lead, &top, "user", &helper.id, json!("own")).await;
    assert!(wrong.status.is_client_error());

    // Someone who manages a folder sees whom to invite, but nothing else about them.
    let guests = lead.get(&format!("/folders/{inner}/grants")).await.ok();
    assert_eq!(
        guests,
        json!([
            {"kind": "group", "id": north, "name": "North", "username": null, "viewer": false,
             "access": "manage", "inherited": "edit"},
            {"kind": "user", "id": helper.id, "name": "HELPER", "username": "helper", "viewer": false,
             "access": "view", "inherited": null},
            {"kind": "user", "id": lead.id, "name": "LEAD", "username": "lead", "viewer": false,
             "access": null, "inherited": "manage"},
            {"kind": "user", "id": viewer.id, "name": "VIEWER", "username": "viewer", "viewer": true,
             "access": null, "inherited": null},
        ])
    );

    // A connection reaches only the designers in a group.
    let main = connection(&admin, &[]).await;
    let tables = format!("/connections/{main}/tables");
    assert_eq!(helper.get(&tables).await.status, StatusCode::FORBIDDEN);
    let grants = json!({"users": [], "groups": [north]});
    admin.put(&format!("/connections/{main}/grants"), grants.clone()).await.ok();
    assert_eq!(admin.get(&format!("/connections/{main}/grants")).await.ok(), grants);
    helper.get(&tables).await.ok();
    assert_eq!(helper.get("/connections").await.ok()[0]["name"], "main");
    assert_eq!(viewer.get(&tables).await.status, StatusCode::FORBIDDEN);
    assert_eq!(viewer.get("/connections").await.ok(), json!([]));
    assert_eq!(lead.get(&tables).await.status, StatusCode::FORBIDDEN);

    // Leaving a group and deleting it take effect at once.
    let form = json!({"name": "North", "members": [viewer.id]});
    admin.put(&format!("/groups/{north}"), form).await.ok();
    assert_eq!(access(&helper, &top).await, json!(null));
    assert_eq!(access(&helper, &inner).await, "view");
    assert_eq!(helper.get(&tables).await.status, StatusCode::FORBIDDEN);
    assert_eq!(admin.get("/groups").await.ok()[0]["members"], json!([viewer.id]));
    admin.call("DELETE", &format!("/groups/{north}"), json!(null)).await.ok();
    assert_eq!(viewer.get("/folders").await.ok(), json!([]));
    invite(&lead, &inner, "user", &helper.id, json!(null)).await.ok();
    assert_eq!(helper.get("/folders").await.ok(), json!([]));
}

/// A report can show each person something else, and they cannot change who they are.
#[tokio::test]
async fn reports_know_who_runs_them() {
    let server = Server::new("person").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let asha = server.user("asha", Role::Viewer, false).await;
    let ben = server.user("ben", Role::Viewer, false).await;
    let folder = folder(&admin, "Sales", &[]).await;
    let staff = group(&admin, "Staff", &[&asha, &ben]).await;
    group(&admin, "Finance", &[&ben]).await;
    invite(&admin, &folder, "group", &staff, json!("view")).await.ok();
    let mut definition = report(
        "Mine",
        json!([{"name": "d",
            "source": {"type": "manual",
                "columns": [{"name": "rep", "type": "text"}, {"name": "amount", "type": "integer"}],
                "rows": [["asha", 11], ["ben", 22], ["carl", 33]]},
            "transform": "if \"Finance\" in globals.groups { rows } \
                          else { rows.filter(|r| r.rep == globals.username) }"}]),
    );
    definition["parameters"] =
        json!([{"name": "who", "type": "text", "default": "=globals.username"}]);
    let cell = |text: &str| json!({"content": {"type": "text", "text": text}});
    definition["body"]["items"] = json!([{"name": "t", "type": "tablix", "dataset": "d",
        "width": 80000, "height": 8000, "columns": [40000, 40000],
        "rows": [{"height": 8000, "cells": [cell("=fields.rep"), cell("=fields.amount")]}],
        "row_groups": [{"group": {"name": "Rows"}}]}]);
    let form = json!({"folder_id": folder, "definition": definition});
    let id = text(&admin.post("/reports", form).await.ok());
    admin.put(&format!("/reports/{id}/published"), json!({"version": 1})).await.ok();

    let rows = async |who: &Client, path: &str, body: Value| {
        let run = who.post(path, body).await.ok();
        let state = who.wait(run.clone()).await;
        assert_eq!(state["status"], "done", "{state}");
        let file = who.get(&format!("/runs/{}/file", run.as_str().unwrap())).await;
        String::from_utf8(file.bytes).unwrap()
    };
    let path = format!("/reports/{id}/runs");
    let csv = json!({"format": "csv"});
    let mine = rows(&asha, &path, csv.clone()).await;
    assert!(mine.contains("11") && !mine.contains("22") && !mine.contains("33"), "{mine}");
    let all = rows(&ben, &path, csv).await;
    assert!(all.contains("11") && all.contains("22") && all.contains("33"), "{all}");
    // A parameter only starts with who they are. Changing it does not change the rows.
    let prompts = asha.get(&format!("/reports/{id}/prompts")).await.ok();
    assert_eq!(prompts[0]["default"], "asha");
    let other = json!({"format": "csv", "params": {"who": "ben"}});
    assert_eq!(rows(&asha, &path, other).await, mine);
    // A preview is run for the person who designs. This one is in no group.
    let draft = json!({"definition": definition, "format": "csv"});
    let none = rows(&admin, "/draft/runs", draft).await;
    assert!(!none.contains("11") && !none.contains("22"), "{none}");

    // The same in a design script, where conditions stand in `transform` and `expr`.
    let table = |name: &str, more: &str| {
        format!(
            r#"report.body.add(#{{ type: "tablix", name: "{name}", dataset: "D", width: mm(60),
                height: mm(6), columns: [mm(60)], {more}
                rows: [#{{ height: mm(6), cells: [#{{ content: #{{ type: "text",
                    text: expr("\"{name}-\" + fields.rep") }} }}] }}],
                row_groups: [#{{ group: #{{ name: "{name} rows" }} }}] }});"#
        )
    };
    let script = format!(
        r#"report.add_dataset(#{{ name: "D", source: #{{ type: "manual",
            columns: [#{{ name: "rep", type: "text" }}], rows: [["asha"], ["ben"]] }},
            transform: "rows.filter(|r| r.rep == globals.username)" }});
        fn layout(report, params, data) {{ {} {} }}"#,
        table("all", ""),
        table("money", r#"y: mm(10), visible: expr("\"Finance\" in globals.groups"),"#)
    );
    let form = json!({"folder_id": folder, "definition": scripted("Scripted", &script)});
    let id = text(&admin.post("/reports", form).await.ok());
    admin.put(&format!("/reports/{id}/published"), json!({"version": 1})).await.ok();
    let path = format!("/reports/{id}/runs");
    let mine = rows(&asha, &path, json!({"format": "csv"})).await;
    assert!(
        mine.contains("all-asha") && !mine.contains("ben") && !mine.contains("money"),
        "{mine}"
    );
    let bens = rows(&ben, &path, json!({"format": "csv"})).await;
    assert!(bens.contains("money-ben") && !bens.contains("asha"), "{bens}");
}

#[tokio::test]
async fn code_needs_permission() {
    let server = Server::new("code").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let coder = server.user("coder", Role::Designer, true).await;
    let designer = server.user("designer", Role::Designer, false).await;
    let folder = folder(&admin, "Sales", &[(&coder, "edit"), (&designer, "edit")]).await;
    let private = self::folder(&admin, "Private", &[(&coder, "edit")]).await;
    let allowed = connection(&admin, &[&coder, &designer]).await;
    let forbidden = {
        let form = json!({"name": "other", "settings": postgres_settings(), "password": "x"});
        text(&admin.post("/connections", form).await.ok())
    };
    let query = |connection: &str, sql: &str| json!({"name": "q", "source": {"type": "query", "connection": connection, "sql": sql}});
    let original = report("R", json!([query(&allowed, "SELECT 1 AS a")]));
    let form = json!({"folder_id": folder, "definition": original});
    let id = text(&coder.post("/reports", form).await.ok());

    let path = format!("/reports/{id}");
    let mut version = 1;
    let changes: [(&str, Value, bool); 7] = [
        (
            "layout",
            {
                let mut r = original.clone();
                r["body"]["items"][0]["text"] = json!("=fields.a + 1");
                r
            },
            true,
        ),
        ("sql", report("R", json!([query(&allowed, "SELECT 2 AS a")])), false),
        ("connection", report("R", json!([query(&forbidden, "SELECT 1 AS a")])), false),
        (
            "script",
            {
                let mut r = original.clone();
                r["script"] = json!("fn f() { 1 }");
                r
            },
            false,
        ),
        (
            "transform",
            {
                let mut r = original.clone();
                r["datasets"][0]["transform"] = json!("rows");
                r
            },
            false,
        ),
        (
            "extra query",
            {
                let mut r = original.clone();
                let mut second = query(&allowed, "SELECT 3 AS a");
                second["name"] = json!("z");
                r["datasets"].as_array_mut().unwrap().push(second);
                r
            },
            false,
        ),
        ("removal", report("R", json!([])), true),
    ];
    for (what, definition, allowed) in changes {
        // Previewing and loading data must obey the same rule as saving.
        let draft = json!({"report_id": id, "definition": definition, "dataset": "q"});
        for path in ["/draft/runs", "/draft/prompts", "/draft/outline", "/draft/data"] {
            let status = designer.post(path, draft.clone()).await.status;
            let forbidden = status == StatusCode::FORBIDDEN;
            assert_eq!(forbidden, !allowed, "{what} on {path}: {status}");
        }
        let save = json!({"base_version": version, "definition": definition});
        let reply = designer.put(&path, save).await;
        assert_eq!(reply.status == StatusCode::OK, allowed, "{what}: {}", reply.status);
        if allowed {
            version += 1;
        }
    }
    // Once removed, the SQL is no longer approved, not even from an older version.
    let back = json!({"base_version": version, "definition": original});
    assert_eq!(designer.put(&path, back).await.status, StatusCode::FORBIDDEN);
    let stale = json!({"base_version": 1, "definition": original});
    assert_eq!(designer.put(&path, stale).await.status, StatusCode::CONFLICT);

    // Writing code does not open connections that were not granted.
    let form = json!({"folder_id": folder, "definition": report("S", json!([query(&forbidden, "SELECT 1")]))});
    coder.post("/reports", form).await.refused(StatusCode::FORBIDDEN, "one of the connections");

    // Shared datasets are how other designers get at the data, if they can see the folder.
    let share = |folder: &str| json!({"folder_id": folder, "definition": query(&allowed, "SELECT :n::int AS a")});
    let visible = text(&coder.post("/datasets", share(&folder)).await.ok());
    let hidden = text(&coder.post("/datasets", share(&private)).await.ok());
    let using = |id: &str| {
        let mut r = report("T", json!([{"name": "d", "source": {"type": "shared", "id": id}}]));
        r["parameters"] = json!([{"name": "n", "type": "integer", "default": 41}]);
        r
    };
    let parameters = designer.get(&format!("/datasets/{visible}/parameters")).await.ok();
    assert_eq!(parameters, json!(["n"]));
    let sample = json!({"definition": using(&visible), "dataset": "d"});
    let sample = designer.post("/draft/data", sample).await.ok();
    assert_eq!(
        (&sample["rows"], &sample["columns"][0]["type"]),
        (&json!([[41]]), &json!("integer"))
    );
    let reply =
        designer.post("/draft/data", json!({"definition": using(&hidden), "dataset": "d"})).await;
    reply.refused(StatusCode::UNPROCESSABLE_ENTITY, "cannot see");

    // The same goes for images, including those named inside an expression.
    let png = include_bytes!("../../../fixtures/logo.png");
    let image = text(&coder.upload(&private, "logo.png", png).await.ok());
    let mut with_image = report("I", json!([]));
    with_image["body"]["items"] = json!([{"name": "i", "type": "image", "width": 1000, "height": 1000,
        "source": format!("=if true {{ \"{image}\" }} else {{ \"\" }}")}]);
    let reply = designer.post("/draft/runs", json!({"definition": with_image})).await;
    reply.refused(StatusCode::UNPROCESSABLE_ENTITY, "cannot see");
    let run = coder.post("/draft/runs", json!({"definition": with_image})).await.ok();
    let run = coder.wait(run).await;
    assert_eq!((&run["status"], &run["warnings"]), (&json!("done"), &json!([])), "{run}");
}

/// A script can show people only their own rows, so not everyone who designs may take it away.
#[tokio::test]
async fn scripts_of_datasets_stay() {
    let server = Server::new("scripts_stay").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let coder = server.user("coder", Role::Designer, true).await;
    let designer = server.user("designer", Role::Designer, false).await;
    let grants = [(&coder, "manage"), (&designer, "manage")];
    let folder = folder(&admin, "Sales", &grants).await;
    let set = |name: &str, person: &str, script: Option<&str>| {
        json!({"name": name, "transform": script, "source": {"type": "manual",
            "columns": [{"name": "who", "type": "text"}], "rows": [[person]]}})
    };
    let own = Some("rows.filter(|r| r.who == globals.username)");
    let why = "remove or change the script";

    let new = json!({"folder_id": folder, "definition": set("d", "a", own)});
    let path = format!("/datasets/{}", text(&coder.post("/datasets", new).await.ok()));
    for changed in [set("d", "a", None), set("e", "b", None), set("d", "a", Some(" "))] {
        designer.put(&path, changed).await.refused(StatusCode::FORBIDDEN, why);
    }
    designer.put(&path, set("e", "b", own)).await.ok();
    coder.put(&path, set("e", "b", None)).await.ok();
    designer.put(&path, set("d", "a", None)).await.ok();

    // The same in a report, where a dataset can go together with its script.
    let start = report("R", json!([set("own", "a", own), set("all", "b", None)]));
    let new = json!({"folder_id": folder, "definition": start});
    let path = format!("/reports/{}", text(&coder.post("/reports", new).await.ok()));
    let save = |version: i32, sets: Value| json!({"base_version": version, "definition": report("R", sets)});
    for sets in [
        json!([set("own", "a", None)]),
        json!([set("own", "c", None)]),
        json!([set("other", "a", None)]),
        json!([set("own", "a", own), set("copy", "a", None)]),
    ] {
        let reply = designer.put(&path, save(1, sets)).await;
        reply.refused(StatusCode::FORBIDDEN, why);
    }
    let renamed = json!([set("mine", "a", own), set("all", "c", None), set("new", "d", None)]);
    designer.put(&path, save(1, renamed)).await.ok();
    designer.put(&path, save(2, json!([set("all", "c", None)]))).await.ok();
}

/// Whoever may run a report sees its pages before that, without its data or definition.
#[tokio::test]
async fn a_report_shows_its_pages_before_it_is_run() {
    let server = Server::new("outline").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let viewer = server.user("viewer", Role::Viewer, false).await;
    let folder = folder(&admin, "Sales", &[(&viewer, "view")]).await;
    let connection = connection(&admin, &[]).await;
    // Neither the queries nor the choices work, and that does not matter yet.
    let query = |name: &str| {
        json!({"name": name, "source": {"type": "query",
        "connection": connection, "sql": "SELECT * FROM missing WHERE id = :region"}})
    };
    let mut designed = report("Designed", json!([query("orders")]));
    designed["parameters"] = json!([{"name": "region", "type": "text", "required": true,
        "options": {"from": "dataset", "dataset": "orders", "value": "id", "label": "id"}}]);
    designed["body"]["items"] = json!([{"name": "t", "type": "text", "width": 50000,
        "height": 5000, "text": "=`${fields.customer} in ${params.region}`"}]);
    let source = json!({"name": "orders", "source": query("orders")["source"]});
    let mut scripted = report("Scripted", json!([]));
    scripted["design"] = json!(format!(
        "report.add_parameter(#{{ name: \"region\", type: \"text\", required: true }});
        report.add_dataset(#{{ name: \"orders\", source: #{{ type: \"query\",
            connection: \"{connection}\", sql: {} }} }});
        fn layout(report, params, data) {{
            for order in data.orders {{
                report.body.add(#{{ type: \"text\", width: mm(50), height: mm(5),
                    text: `${{order.customer}} in ${{params.region}}` }});
            }}
        }}",
        source["source"]["sql"]
    ));
    for definition in [designed, scripted] {
        // The designer gets them without saving.
        let pages = admin.post("/draft/outline", json!({"definition": definition})).await;
        assert!(pages.status.is_success() && pages.bytes.starts_with(b"%PDF"));
        let form = json!({"folder_id": folder, "definition": definition});
        let id = text(&admin.post("/reports", form).await.ok());
        admin.put(&format!("/reports/{id}/published"), json!({"version": 1})).await.ok();
        let pages = viewer.get(&format!("/reports/{id}/outline")).await;
        let shown = String::from_utf8_lossy(&pages.bytes);
        assert!(pages.status.is_success() && shown.starts_with("%PDF"), "{shown}");
        assert_eq!(pages.headers[header::CONTENT_TYPE], "application/pdf");
    }
    for client in [&viewer, &admin] {
        assert_eq!(client.get("/runs").await.ok(), json!([]));
    }
}

/// A report whose cities depend on the country, and whose rows depend on who runs it.
fn of_cities(connection: &str) -> Value {
    let query = |name: &str, sql: &str| {
        json!({"name": name,
        "source": {"type": "query", "connection": connection, "sql": sql}})
    };
    let cities = "SELECT * FROM (VALUES ('FR', 'Lyon', 1), ('FR', 'Paris', 2), ('IT', 'Rome', 3))
        t(country, city, id) WHERE country = :country ORDER BY id";
    let mut definition = report(
        "Cities",
        json!([
            query(
                "countries",
                "SELECT * FROM (VALUES ('FR', 'France'), ('IT', 'Italy')) t(code, name)"
            ),
            query("cities", cities),
            query("rows", "SELECT :who::text AS who, c AS city FROM unnest(:cities::bigint[]) c"),
        ]),
    );
    definition["parameters"] = json!([
        {"name": "who", "type": "text", "required": true, "hidden": true, "default": "=globals.username"},
        {"name": "country", "type": "text", "required": true,
         "options": {"from": "dataset", "dataset": "countries", "value": "code", "label": "name"}},
        {"name": "cities", "type": "integer", "required": true, "multi": true,
         "default_from": {"dataset": "cities", "value": "id"},
         "options": {"from": "dataset", "dataset": "cities", "value": "id", "label": "city"}},
    ]);
    definition["body"]["items"] = json!([{"type": "tablix", "name": "T", "x": 0, "y": 0,
        "width": 20000, "height": 6000, "dataset": "rows", "columns": [20000, 20000],
        "row_groups": [{"group": {"name": "Row"}}],
        "rows": [{"height": 6000, "cells": [{"content": {"type": "text", "text": "=fields.who"}},
            {"content": {"type": "text", "text": "=fields.city"}}]}]}]);
    definition
}

#[tokio::test]
async fn choices_depend_on_other_parameters() {
    let server = Server::new("dependent").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let viewer = server.user("viewer", Role::Viewer, false).await;
    let folder = folder(&admin, "Sales", &[(&viewer, "view")]).await;
    let connection = connection(&admin, &[]).await;
    let form = json!({"folder_id": folder, "definition": of_cities(&connection)});
    let id = text(&admin.post("/reports", form).await.ok());
    admin.put(&format!("/reports/{id}/published"), json!({"version": 1})).await.ok();
    let path = format!("/reports/{id}/prompts");
    let ask = async |params: Value| {
        let prompts = viewer.post(&path, json!({"params": params})).await.ok();
        let [_, cities] = &prompts.as_array().unwrap()[..] else { panic!("{prompts}") };
        assert_eq!(cities["needs"], json!(["country"]));
        let labels = cities["options"].as_array().unwrap().iter().map(|o| text(&o["label"]));
        (labels.collect::<Vec<_>>().join(" "), cities["default"].clone())
    };

    // Nothing to choose from yet, and the query is not even tried.
    assert_eq!(ask(json!({})).await, (String::new(), json!([])));
    assert_eq!(ask(json!({"country": "FR"})).await, ("Lyon Paris".into(), json!([1, 2])));
    // What was chosen before does not matter once the country is another one.
    let changed = json!({"country": "IT", "cities": [1]});
    assert_eq!(ask(changed).await, ("Rome".into(), json!([3])));
    // Somebody is still typing.
    assert_eq!(ask(json!({"country": "XX"})).await, (String::new(), json!([])));
    assert_eq!(ask(json!({"country": ["FR", "IT"]})).await.0, "");

    let run = async |params: Value| {
        let form = json!({"params": params, "format": "csv"});
        let run = viewer.post(&format!("/reports/{id}/runs"), form).await.ok();
        let run = viewer.wait(run).await;
        if run["status"] != "done" {
            return run["problems"].to_string();
        }
        let file = viewer.get(&format!("/runs/{}/file", text(&run["id"]))).await;
        String::from_utf8(file.bytes).unwrap().trim_start_matches('\u{feff}').replace("\r\n", " ")
    };
    // Without a choice it starts with all of them, as the form shows.
    assert_eq!(run(json!({"country": "FR"})).await, "viewer,1 viewer,2 ");
    assert_eq!(run(json!({"country": "FR", "cities": [2]})).await, "viewer,2 ");
    let wrong = run(json!({"country": "IT", "cities": [2]})).await;
    assert!(wrong.contains("not one of the choices"), "{wrong}");
    assert!(run(json!({})).await.contains("a value is needed"));

    // A dataset for choices cannot use what is asked later.
    let mut definition = of_cities(&connection);
    definition["parameters"].as_array_mut().unwrap().swap(1, 2);
    let reply = admin.post("/draft/prompts", json!({"definition": definition})).await;
    reply.refused(StatusCode::UNPROCESSABLE_ENTITY, "country");
}

#[tokio::test]
async fn hidden_parameters_are_not_for_everybody() {
    let server = Server::new("hidden").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let designer = server.user("designer", Role::Designer, false).await;
    let reader = server.user("reader", Role::Designer, false).await;
    // An invitation to change things does nothing more for a viewer.
    let viewer = server.user("viewer", Role::Viewer, false).await;
    let people = [(&designer, "edit"), (&reader, "view"), (&viewer, "edit")];
    let folder = folder(&admin, "Sales", &people).await;
    let connection = connection(&admin, &[]).await;
    let form = json!({"folder_id": folder, "definition": of_cities(&connection)});
    let id = text(&admin.post("/reports", form).await.ok());
    admin.put(&format!("/reports/{id}/published"), json!({"version": 1})).await.ok();
    let (prompts, runs) = (format!("/reports/{id}/prompts"), format!("/reports/{id}/runs"));

    let invalid = StatusCode::UNPROCESSABLE_ENTITY;
    let form = json!({"params": {"who": "boss", "country": "IT"}, "format": "csv"});
    for client in [&reader, &viewer] {
        assert!(!client.get(&prompts).await.ok().to_string().contains("who"));
        for path in [&prompts, &runs] {
            let reply = client.post(path, form.clone()).await;
            assert_eq!(
                (reply.status, &reply.json()["problems"][0]["component"]),
                (invalid, &json!("who"))
            );
        }
        // No value at all gives the one of the report.
        let empty = json!({"params": {"who": "", "country": "IT"}});
        let run = client.post(&runs, empty).await.ok();
        assert_eq!(client.wait(run).await["status"], "done");
    }
    let listed = designer.get(&prompts).await.ok();
    assert_eq!((&listed[0]["name"], &listed[0]["hidden"]), (&json!("who"), &json!(true)));
    let run = designer.post(&runs, form).await.ok();
    let run = designer.wait(run).await;
    let file = designer.get(&format!("/runs/{}/file", text(&run["id"]))).await;
    assert_eq!(String::from_utf8(file.bytes).unwrap(), "\u{feff}boss,3\r\n");

    // Without a value it shows nothing, and says whom to ask.
    let mut definition = of_cities(&connection);
    definition["parameters"][0]["default"] = Value::Null;
    admin
        .put(&format!("/reports/{id}"), json!({"base_version": 1, "definition": definition}))
        .await
        .ok();
    admin.put(&format!("/reports/{id}/published"), json!({"version": 2})).await.ok();
    let run = viewer.post(&runs, json!({"params": {"country": "IT"}})).await.ok();
    let failed = viewer.wait(run).await;
    assert!(failed["problems"].to_string().contains("only people who can change the report"));
}

#[tokio::test]
async fn running_reports() {
    let server = Server::new("running").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let viewer = server.user("viewer", Role::Viewer, false).await;
    let folder = folder(&admin, "Sales", &[(&viewer, "view")]).await;
    let connection = connection(&admin, &[]).await;
    let query = |name: &str, sql: &str| json!({"name": name, "source": {"type": "query", "connection": connection, "sql": sql}});
    let mut definition = report(
        "Orders",
        json!([
            query(
                "orders",
                "SELECT n AS id, :region::text AS region FROM generate_series(1, :top) n"
            ),
            query("regions", "SELECT * FROM (VALUES ('N', 'North'), ('S', 'South')) t(code, name)"),
        ]),
    );
    definition["parameters"] = json!([
        {"name": "region", "type": "text", "required": true, "label": "Region",
         "options": {"from": "dataset", "dataset": "regions", "value": "code", "label": "name"}},
        {"name": "top", "type": "integer", "default": "=1 + 2"},
    ]);
    // The designer can show the fields before any value is given.
    let sample = json!({"definition": definition, "dataset": "orders"});
    let sample = admin.post("/draft/data", sample).await.ok();
    assert_eq!(sample["columns"][1], json!({"name": "region", "type": "text"}));

    let form = json!({"folder_id": folder, "definition": definition});
    let id = text(&admin.post("/reports", form).await.ok());
    admin.put(&format!("/reports/{id}/published"), json!({"version": 1})).await.ok();

    let prompts = viewer.get(&format!("/reports/{id}/prompts")).await.ok();
    assert_eq!(prompts[0]["options"][1], json!({"value": "S", "label": "South"}));
    assert_eq!((&prompts[1]["default"], &prompts[1]["options"]), (&json!(3), &json!(null)));

    let start = async |params: Value| {
        let run = viewer.post(&format!("/reports/{id}/runs"), json!({"params": params})).await.ok();
        viewer.wait(run).await
    };
    let done = start(json!({"region": "N", "top": 5})).await;
    assert_eq!((&done["status"], &done["pages"]), (&json!("done"), &json!(1)), "{done}");
    let path = format!("/runs/{}/file", text(&done["id"]));
    let pdf = viewer.get(&path).await;
    assert!(pdf.bytes.starts_with(b"%PDF"));
    assert_eq!(pdf.headers[header::CONTENT_TYPE], "application/pdf");
    // Not even an admin sees what someone else ran.
    assert_eq!(admin.get(&path).await.status, StatusCode::NOT_FOUND);

    for (params, message) in [
        (json!({}), "a value is needed"),
        (json!({"region": "X"}), "not one of the choices"),
        (json!({"region": "N", "top": "many"}), "not a whole number"),
        (json!({"region": "N", "other": 1}), "no parameter with this name"),
    ] {
        let failed = start(params).await;
        assert_eq!(failed["status"], "failed");
        assert!(failed["problems"].to_string().contains(message), "{failed}");
    }

    // Viewers keep running the published version, whatever is saved later.
    let mut broken = definition.clone();
    broken["body"]["items"][0]["text"] = json!("=nonsense(");
    let save = json!({"base_version": 1, "definition": broken});
    assert_eq!(admin.put(&format!("/reports/{id}"), save).await.ok(), json!(2));
    assert_eq!(start(json!({"region": "S"})).await["status"], "done");
    let publish = admin.put(&format!("/reports/{id}/published"), json!({"version": 2})).await;
    assert_eq!(publish.json()["problems"][0]["component"], "title");
    admin.put(&format!("/reports/{id}/published"), json!({"version": null})).await.ok();
    assert_eq!(viewer.get(&format!("/reports/{id}/prompts")).await.status, StatusCode::NOT_FOUND);

    // A connection cannot be removed while a report needs it.
    let delete = admin.call("DELETE", &format!("/connections/{connection}"), Value::Null).await;
    delete.refused(StatusCode::CONFLICT, "still used by");

    // Expired output disappears, and so do files nobody knows. Other files are left alone.
    let output = server.dir.join("data/output");
    let count = || std::fs::read_dir(&output).unwrap().count();
    assert_eq!(count(), 2);
    std::fs::write(output.join("notes.txt"), "mine").unwrap();
    sqlx::query("UPDATE runs SET expires_at = now() - interval '1 second'")
        .execute(&server.app.db)
        .await
        .unwrap();
    assert_eq!(viewer.get(&path).await.status, StatusCode::NOT_FOUND);
    runs::clean_up(&server.app).await.unwrap();
    assert_eq!(count(), 1);
}

/// A definition made by a script, as the browser sends it.
fn scripted(name: &str, design: &str) -> Value {
    json!({"schema_version": 1, "name": name, "body": {}, "design": design})
}

fn source(connection: &str, sql: &str) -> String {
    format!(
        "report.add_dataset(#{{ name: \"q\", source: #{{ type: \"query\", \
         connection: \"{connection}\", sql: \"{sql}\" }} }});\n"
    )
}

const EMPTY_LAYOUT: &str = "fn layout(report, params, data) {}";

#[tokio::test]
async fn design_scripts_need_permission() {
    let server = Server::with("scripts", |c| c.run_timeout = Duration::from_secs(2)).await;
    let admin = server.user("admin", Role::Admin, false).await;
    let coder = server.user("coder", Role::Designer, true).await;
    let designer = server.user("designer", Role::Designer, false).await;
    let viewer = server.user("viewer", Role::Viewer, false).await;
    let grants = [(&coder, "edit"), (&designer, "edit"), (&viewer, "view")];
    let folder = folder(&admin, "Sales", &grants).await;
    let private = self::folder(&admin, "Private", &[(&coder, "edit")]).await;
    let allowed = connection(&admin, &[&coder]).await;
    let forbidden = {
        let form = json!({"name": "other", "settings": postgres_settings(), "password": "x"});
        text(&admin.post("/connections", form).await.ok())
    };
    let design = format!("{}{EMPTY_LAYOUT}", source(&allowed, "SELECT 1 AS a"));

    // What the browser says about the datasets does not count.
    let mut hiding = scripted("R", &format!("{}{EMPTY_LAYOUT}", source(&forbidden, "SELECT 1")));
    hiding["datasets"] =
        json!([{"name": "q", "source": {"type": "manual", "columns": [], "rows": []}}]);
    let form = json!({"folder_id": folder, "definition": hiding});
    coder.post("/reports", form).await.refused(StatusCode::FORBIDDEN, "one of the connections");
    for path in ["/draft/runs", "/draft/prompts", "/draft/outline", "/draft/data", "/draft/design"]
    {
        let draft = json!({"definition": hiding, "dataset": "q"});
        coder.post(path, draft).await.refused(StatusCode::FORBIDDEN, "one of the connections");
        let draft = json!({"definition": scripted("R", &design), "dataset": "q"});
        designer.post(path, draft).await.refused(StatusCode::FORBIDDEN, "scripts");
        let draft = json!({"definition": scripted("R", EMPTY_LAYOUT), "dataset": "q"});
        viewer.post(path, draft).await.refused(StatusCode::FORBIDDEN, "viewers");
    }

    let form = json!({"folder_id": folder, "definition": scripted("R", &design)});
    let id = text(&coder.post("/reports", form).await.ok());
    let path = format!("/reports/{id}");
    let stored = designer.get(&path).await.ok()["definition"].clone();
    assert_eq!(stored["datasets"][0]["source"]["connection"], json!(allowed));
    // Someone who may not write code can keep the script and rename the report, and no more.
    let mut renamed = stored.clone();
    renamed["name"] = json!("Renamed");
    let save = json!({"base_version": 1, "definition": renamed});
    assert_eq!(designer.put(&path, save).await.ok(), json!(2));
    let mut changed = stored.clone();
    changed["design"] = json!(format!("{design} "));
    let save = json!({"base_version": 2, "definition": changed});
    designer.put(&path, save).await.refused(StatusCode::FORBIDDEN, "scripts");
    // The script counts as a use of the connection.
    let delete = admin.call("DELETE", &format!("/connections/{allowed}"), Value::Null).await;
    delete.refused(StatusCode::CONFLICT, "still used by");

    // Images are those written in the script.
    let png = include_bytes!("../../../fixtures/logo.png");
    let image = text(&admin.upload(&private, "logo.png", png).await.ok());
    let show = |source: &str| {
        let layout = format!(
            "report.body.add(#{{ type: \"image\", source: {source}, width: 1000, height: 1000 }});"
        );
        json!({"definition": scripted("I", &format!("fn layout(report, params, data) {{ {layout} }}"))})
    };
    let run = coder.post("/draft/runs", show(&format!("\"{image}\""))).await.ok();
    let run = coder.wait(run).await;
    assert_eq!((&run["status"], &run["warnings"]), (&json!("done"), &json!([])), "{run}");
    let (start, end) = image.split_at(9);
    let run = coder.post("/draft/runs", show(&format!("\"{start}\" + \"{end}\""))).await.ok();
    let run = coder.wait(run).await;
    assert!(run["warnings"].to_string().contains("there is no image"), "{run}");
    let outsider = server.user("outsider", Role::Designer, true).await;
    let reply = outsider.post("/draft/runs", show(&format!("\"{image}\""))).await;
    reply.refused(StatusCode::UNPROCESSABLE_ENTITY, "cannot see");

    // Other ids in a script are not images: values, and what is only mentioned in a remark.
    let key = "0b2f4a1c-7d3e-4f5a-9b6c-1d2e3f4a5b6c";
    let query = source(&allowed, &format!("SELECT '{key}'::uuid AS a"));
    let ids = format!(
        "// {}{query}fn layout(report, params, data) {{ data.q.matching(\"a\", \"{key}\"); }}",
        source(&forbidden, "SELECT 1")
    );
    let form = json!({"folder_id": folder, "definition": scripted("Ids", &ids)});
    coder.post("/reports", form.clone()).await.ok();
    let run = coder.post("/draft/runs", form).await.ok();
    let run = coder.wait(run).await;
    assert_eq!((&run["status"], &run["warnings"]), (&json!("done"), &json!([])), "{run}");

    // A file that is no image is not handed to the script, whoever may see it.
    let csv = text(&admin.upload(&private, "a.csv", b"a\n1\n").await.ok());
    let run = coder.post("/draft/runs", show(&format!("\"{csv}\""))).await.ok();
    let run = coder.wait(run).await;
    assert!(run["warnings"].to_string().contains("there is no image"), "{run}");

    // Endless scripts end, wherever they start. Without permission they do not even start.
    let endless = scripted("E", &format!("while true {{}}\n{EMPTY_LAYOUT}"));
    let started = std::time::Instant::now();
    let form = json!({"folder_id": folder, "definition": endless});
    let (save, check, preview) = tokio::join!(
        coder.post("/reports", form),
        coder.post("/draft/check", endless.clone()),
        coder.post("/draft/runs", json!({"definition": endless})),
    );
    for reply in [save, check, preview] {
        reply.refused(StatusCode::UNPROCESSABLE_ENTITY, "takes too long");
    }
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    assert_eq!(designer.post("/draft/check", endless.clone()).await.ok(), json!([]));
    let check = viewer.post("/draft/check", endless).await;
    check.refused(StatusCode::FORBIDDEN, "viewers");
}

#[tokio::test]
async fn a_report_made_by_a_script() {
    let server = Server::new("scripted").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let viewer = server.user("viewer", Role::Viewer, false).await;
    let folder = folder(&admin, "Sales", &[(&viewer, "view")]).await;
    let connection = connection(&admin, &[]).await;
    let query = "SELECT n % 2 AS who, n FROM generate_series(1, :top) n ORDER BY n";
    let design = format!(
        r##"report.add_parameter(#{{ name: "top", type: "integer", "default": 4 }});
{}fn layout(report, params, data) {{
    let y = 0;
    for who in data.q.distinct("who") {{
        report.body.add(#{{ type: "text", y: y, width: mm(60), height: mm(6), new_page: true,
            text: `Customer ${{who}}` }});
        report.body.add(#{{ type: "tablix", y: y + mm(8), width: mm(20), height: mm(6),
            dataset: "q", filter: expr("fields.who == " + quoted(who)), columns: [mm(20)],
            rows: [#{{ height: mm(6), cells: [#{{ content: #{{ type: "text", text: expr("double(fields.n)") }} }}] }}],
            row_groups: [#{{ group: #{{ name: "Rows " + who }} }}] }});
        y += mm(30);
    }}
}}
fn double(x) {{ x * 2 }}"##,
        source(&connection, query)
    );
    let definition = scripted("Orders", &design);
    assert_eq!(admin.post("/draft/check", definition.clone()).await.ok(), json!([]));
    let form = json!({"folder_id": folder, "definition": definition});
    let id = text(&admin.post("/reports", form).await.ok());
    admin.put(&format!("/reports/{id}/published"), json!({"version": 1})).await.ok();

    let prompts = viewer.get(&format!("/reports/{id}/prompts")).await.ok();
    assert_eq!(prompts[0]["default"], json!(4));
    let start = async |format: &str| {
        let form = json!({"params": {"top": 3}, "format": format});
        let run = viewer.post(&format!("/reports/{id}/runs"), form).await.ok();
        let done = viewer.wait(run).await;
        assert_eq!((&done["status"], &done["warnings"]), (&json!("done"), &json!([])), "{done}");
        done
    };
    assert_eq!(start("pdf").await["pages"], json!(2));
    let csv = start("csv").await;
    let file = viewer.get(&format!("/runs/{}/file", text(&csv["id"]))).await;
    assert_eq!(String::from_utf8(file.bytes).unwrap(), "\u{feff}2\r\n6\r\n\r\n4\r\n");

    // Its result can be taken over by drag and drop.
    let draft = json!({"definition": definition, "params": {"top": 1}});
    let made = admin.post("/draft/design", draft).await.ok();
    assert_eq!(made["design"], json!(null));
    assert_eq!(made["script"], "fn double(x) { x * 2 }");
    assert_eq!(made["body"]["items"].as_array().unwrap().len(), 2);
    assert_eq!(made["body"]["items"][0]["text"], "Customer 1");
    let script = text(&admin.post("/draft/script", made.clone()).await.ok());
    assert!(script.contains("text: \"Customer 1\""), "{script}");
    let designed = json!({"definition": made});
    admin
        .post("/draft/design", designed)
        .await
        .refused(StatusCode::UNPROCESSABLE_ENTITY, "not made by a script");

    // Mistakes come with their place.
    let broken = scripted("Orders", "fn layout(report, params, data) {\n  data.none\n}");
    let run = admin.post("/draft/runs", json!({"definition": broken})).await.ok();
    let run = admin.wait(run).await;
    let expected = json!([{"component": "Design script", "message": "there is no dataset \"none\"", "line": 2, "column": 7}]);
    assert_eq!(run["problems"], expected);
    let save = json!({"base_version": 1, "definition": scripted("Orders", "report.nope;")});
    let reply = admin.put(&format!("/reports/{id}"), save).await;
    reply.refused(StatusCode::UNPROCESSABLE_ENTITY, "problems");
}

#[tokio::test]
async fn exporting_tables() {
    let server = Server::new("exporting").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let coder = server.user("coder", Role::Designer, true).await;
    let viewer = server.user("viewer", Role::Viewer, false).await;
    let shared = folder(&admin, "Shared", &[(&coder, "manage"), (&viewer, "view")]).await;
    let source = json!({"name": "d", "source": {"type": "manual",
        "columns": [{"name": "shown", "type": "text"}, {"name": "hidden", "type": "text"}],
        "rows": [["=1+1", "salary"], ["b", "salary"]]}});
    let mut table = report("Städte", json!([source]));
    table["body"]["items"] = json!([{"type": "tablix", "name": "T", "x": 0, "y": 0,
        "width": 20000, "height": 6000, "dataset": "d", "columns": [20000],
        "row_groups": [{"group": {"name": "Row"}}],
        "rows": [{"height": 6000, "cells": [{"content": {"type": "text", "text": "=fields.shown"}}]}]}]);
    let new = json!({"folder_id": shared, "definition": table});
    let id = text(&coder.post("/reports", new).await.ok());
    coder.put(&format!("/reports/{id}/published"), json!({"version": 1})).await.ok();

    let start = async |format: &str| {
        let form = json!({"params": {}, "format": format});
        let run = viewer.post(&format!("/reports/{id}/runs"), form).await.ok();
        let done = viewer.wait(run).await;
        assert_eq!((&done["status"], &done["format"]), (&json!("done"), &json!(format)), "{done}");
        done
    };
    let (csv, xlsx) = (start("csv").await, start("xlsx").await);
    let path = |run: &Value| format!("/runs/{}/file", text(&run["id"]));
    let file = viewer.get(&path(&csv)).await;
    assert_eq!(String::from_utf8(file.bytes).unwrap(), "\u{feff}'=1+1\r\nb\r\n");
    assert_eq!(file.headers[header::CONTENT_TYPE], "text/csv; charset=utf-8");
    let disposition = file.headers[header::CONTENT_DISPOSITION].to_str().unwrap();
    assert_eq!(disposition, "attachment; filename*=UTF-8''St%C3%A4dte.csv");
    let file = viewer.get(&path(&xlsx)).await;
    assert!(file.bytes.starts_with(b"PK"));
    assert_eq!(admin.get(&path(&csv)).await.status, StatusCode::NOT_FOUND);
    assert_eq!(csv["pages"], json!(null));

    let bad = json!({"format": "../../x"});
    let reply = viewer.post(&format!("/reports/{id}/runs"), bad).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    let nothing = json!({"definition": report("Empty", json!([])), "format": "xlsx"});
    let run = coder.post("/draft/runs", nothing).await.ok();
    let failed = coder.wait(run).await;
    assert!(failed["error"].as_str().unwrap().contains("no table"), "{failed}");

    // Old files go, whatever their kind.
    let output = server.app.config.data_dir.join("output");
    let files = || std::fs::read_dir(&output).unwrap().count();
    assert_eq!(files(), 2);
    let expire = "UPDATE runs SET expires_at = now() - interval '1 second'";
    sqlx::query(expire).execute(&server.app.db).await.unwrap();
    runs::clean_up(&server.app).await.unwrap();
    assert_eq!(files(), 0);
}

#[tokio::test]
async fn stopping_runs() {
    let server = Server::with("stopping", |c| {
        c.workers = 1;
        c.run_timeout = Duration::from_secs(3);
    })
    .await;
    let admin = server.user("admin", Role::Admin, false).await;
    let connection = connection(&admin, &[]).await;
    let sleep = json!({"name": "q", "source": {"type": "query", "connection": connection,
        "sql": "SELECT 1 AS a FROM pg_sleep(30)"}});
    let forever = json!({"name": "d", "transform": "loop { } rows", "source": {"type": "manual",
        "columns": [{"name": "a", "type": "integer"}], "rows": [[1]]}});
    let begin = async |dataset: &Value| {
        let draft = json!({"definition": report("Slow", json!([dataset]))});
        admin.post("/draft/runs", draft).await.ok()
    };
    // One works, and the next waits behind it. Both can be cancelled.
    let started = std::time::Instant::now();
    let (first, second) = (begin(&sleep).await, begin(&sleep).await);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let state =
        async |run: &Value| admin.get(&format!("/runs/{}", text(run))).await.ok()["status"].clone();
    assert_eq!((state(&first).await, state(&second).await), (json!("running"), json!("queued")));
    for run in [&second, &first] {
        admin.post(&format!("/runs/{}/cancel", text(run)), Value::Null).await.ok();
        assert_eq!(admin.wait(run.clone()).await["status"], "cancelled");
    }
    // Being "cancelled" shows that it beat the timeout. The limit is generous because it only has
    // to show that nobody waited for the query, even on a busy machine.
    assert!(started.elapsed() < Duration::from_secs(15), "{:?}", started.elapsed());

    // The worker is free again, and neither slow SQL nor a slow script holds it for long.
    for dataset in [&sleep, &forever] {
        let started = std::time::Instant::now();
        let ended = admin.wait(begin(dataset).await).await;
        assert_eq!(ended["status"], "failed", "{ended}");
        assert!(started.elapsed() < Duration::from_secs(6), "{ended}");
    }
    let quick = json!({"name": "d", "source": forever["source"]});
    assert_eq!(admin.wait(begin(&quick).await).await["status"], "done");

    let mut runs = Vec::new();
    for _ in 0..5 {
        runs.push(begin(&sleep).await);
    }
    let draft = json!({"definition": report("Slow", json!([]))});
    let sixth = admin.post("/draft/runs", draft).await;
    sixth.refused(StatusCode::TOO_MANY_REQUESTS, "other reports");
    for run in runs {
        admin.post(&format!("/runs/{}/cancel", text(&run)), Value::Null).await.ok();
        admin.wait(run).await;
    }
}

/// Designers who may not write code can still choose tables of a connection they were given.
#[tokio::test]
async fn choosing_tables() {
    let server = Server::new("tables").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let designer = server.user("designer", Role::Designer, false).await;
    let other = server.user("other", Role::Designer, false).await;
    let coder = server.user("coder", Role::Designer, true).await;
    let edit = [(&designer, "edit"), (&other, "edit"), (&coder, "edit")];
    let folder = folder(&admin, "Sales", &edit).await;
    let path = server.dir.join("allowed/shop.db");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TABLE kinds (id INTEGER PRIMARY KEY, name TEXT);
             CREATE TABLE items (id INTEGER PRIMARY KEY, kind INTEGER REFERENCES kinds, sold DATE);
             INSERT INTO kinds VALUES (1, 'tea'), (2, 'coffee');
             INSERT INTO items VALUES (1, 1, '2026-01-01'), (2, 2, '2026-01-02'), (3, NULL, NULL);",
        )
        .unwrap();
    let form = json!({"name": "shop", "settings": {"type": "sqlite", "path": path}});
    let shop = text(&admin.post("/connections", form.clone()).await.ok());
    let mut second = form;
    second["name"] = json!("hidden");
    let hidden = text(&admin.post("/connections", second).await.ok());
    let grants = format!("/connections/{shop}/grants");
    admin.put(&grants, json!({"users": [designer.id, coder.id], "groups": []})).await.ok();

    // Looking around.
    assert_eq!(designer.get("/connections").await.ok()[0]["name"], "shop");
    let list = designer.get(&format!("/connections/{shop}/tables")).await.ok();
    let tables = json!([{"schema": null, "name": "items"}, {"schema": null, "name": "kinds"}]);
    assert_eq!(list, json!({"tables": tables, "cut_off": false}));
    let items = designer.get(&format!("/connections/{shop}/table?name=items")).await.ok();
    assert_eq!(items["columns"][2]["type"], "date");
    assert_eq!(items["links"][0]["to"]["name"], "kinds");
    let gone = designer.get(&format!("/connections/{shop}/table?name=gone")).await;
    gone.refused(StatusCode::UNPROCESSABLE_ENTITY, "does not exist");
    for (who, connection) in [(&designer, &hidden), (&other, &shop)] {
        for path in ["tables", "table?name=items"] {
            let reply = who.get(&format!("/connections/{connection}/{path}")).await;
            reply.refused(StatusCode::FORBIDDEN, "one of the connections");
        }
    }

    let query = |connection: &str, test: &str| {
        json!({"name": "q", "source": {"type": "tables", "connection": connection,
            "tables": [
                {"id": "i", "schema": null, "name": "items", "join": null},
                {"id": "k", "schema": null, "name": "kinds",
                 "join": {"required": false, "on": [{"column": "id", "to": {"table": "i", "column": "kind"}}]}}],
            "columns": [{"table": "i", "column": "id", "name": "a"}, {"table": "k", "column": "name", "name": "kind"}],
            "filters": [{"table": "i", "column": "sold", "type": "date", "zoned": false, "test": test,
                         "value": {"parameter": "day"}, "optional": true}],
            "sort": [{"table": "i", "column": "id", "descending": true}]}})
    };
    let with = |dataset: Value| {
        let mut r = report("R", json!([dataset]));
        r["parameters"] = json!([{"name": "day", "type": "date"}]);
        r
    };
    let definition = with(query(&shop, "is"));
    let sample = json!({"definition": definition, "dataset": "q"});
    let all = designer.post("/draft/data", sample.clone()).await.ok();
    assert_eq!(all["rows"], json!([[3, null], [2, "coffee"], [1, "tea"]]));
    let mut one = sample;
    one["params"] = json!({"day": "2026-01-02"});
    assert_eq!(designer.post("/draft/data", one).await.ok()["rows"], json!([[2, "coffee"]]));
    let form = json!({"folder_id": folder, "definition": definition});
    let id = text(&designer.post("/reports", form.clone()).await.ok());
    let run = designer.post("/draft/runs", json!({"definition": definition})).await.ok();
    assert_eq!(designer.wait(run).await["status"], "done");

    // Someone without the connection may change the layout, but nothing about the query.
    other.post("/reports", form).await.refused(StatusCode::FORBIDDEN, "one of the connections");
    let mut layout = definition.clone();
    layout["body"]["items"][0]["text"] = json!("=fields.a + 1");
    let version =
        |base: u32, definition: &Value| json!({"base_version": base, "definition": definition});
    let report_path = format!("/reports/{id}");
    other.put(&report_path, version(1, &layout)).await.ok();
    let changed = with(query(&shop, "is_not"));
    let reply = other.put(&report_path, version(2, &changed)).await;
    reply.refused(StatusCode::FORBIDDEN, "one of the connections");
    for path in ["/draft/runs", "/draft/prompts", "/draft/outline", "/draft/data"] {
        let draft = json!({"report_id": id, "definition": changed, "dataset": "q"});
        other.post(path, draft).await.refused(StatusCode::FORBIDDEN, "one of the connections");
    }
    designer.put(&report_path, version(2, &changed)).await.ok();
    let reply = designer.put(&report_path, version(3, &with(query(&hidden, "is")))).await;
    reply.refused(StatusCode::FORBIDDEN, "one of the connections");

    // It is still no way to run SQL or a script.
    let sql =
        json!({"name": "q", "source": {"type": "query", "connection": shop, "sql": "SELECT 1"}});
    let reply = designer.put(&report_path, version(3, &with(sql))).await;
    reply.refused(StatusCode::FORBIDDEN, "may not add or change SQL");
    let mut script = query(&shop, "is_not");
    script["transform"] = json!("rows");
    let reply = designer.put(&report_path, version(3, &with(script))).await;
    reply.refused(StatusCode::FORBIDDEN, "may not add or change SQL");
    let mut sneaky = query(&shop, "is");
    sneaky["source"]["filters"][0]["test"] = json!("= 1 OR 1");
    let reply =
        designer.post("/draft/data", json!({"definition": with(sneaky), "dataset": "q"})).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);

    // As a shared dataset it tells which parameters it needs.
    let form = json!({"folder_id": folder, "definition": query(&shop, "is")});
    let shared = text(&designer.post("/datasets", form).await.ok());
    let needed = other.get(&format!("/datasets/{shared}/parameters")).await.ok();
    assert_eq!(needed, json!(["day"]));
    let using = with(json!({"name": "q", "source": {"type": "shared", "id": shared}}));
    let sample = json!({"definition": using, "dataset": "q", "params": {"day": "2026-01-01"}});
    assert_eq!(other.post("/draft/data", sample).await.ok()["rows"], json!([[1, "tea"]]));
    let used = admin.call("DELETE", &format!("/connections/{shop}"), Value::Null).await;
    used.refused(StatusCode::CONFLICT, "still used by");

    // Being made a viewer ends it, also after becoming a designer again.
    let role = |role: &str| json!({"display_name": "D", "role": role, "can_write_code": false, "disabled": false});
    let tables = format!("/connections/{shop}/tables");
    let person = format!("/users/{}", designer.id);
    for now in ["viewer", "designer"] {
        admin.put(&person, role(now)).await.ok();
        assert_eq!(designer.get(&tables).await.status, StatusCode::FORBIDDEN, "{now}");
        assert_eq!(designer.get("/connections").await.ok(), json!([]), "{now}");
    }
    assert_eq!(admin.get(&grants).await.ok()["users"], json!([coder.id]));
    admin.put(&grants, json!({"users": [admin.id, coder.id], "groups": []})).await.ok();
    assert_eq!(admin.get(&grants).await.ok()["users"], json!([coder.id]));
}

#[tokio::test]
async fn connections_and_files() {
    let server = Server::new("connections").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let folder = folder(&admin, "Data", &[]).await;
    let id = connection(&admin, &[]).await;

    // The password never comes back, and is not stored readably.
    let listed = admin.get("/connections").await;
    assert!(!String::from_utf8_lossy(&listed.bytes).contains(&db_password()));
    let secret: Vec<u8> = sqlx::query_scalar("SELECT secret FROM connections")
        .fetch_one(&server.app.db)
        .await
        .unwrap();
    assert!(!secret.windows(db_password().len()).any(|w| w == db_password().as_bytes()));

    // It cannot be sent to a different server without typing it again.
    let mut elsewhere = postgres_settings();
    elsewhere["host"] = json!("evil.test");
    let path = format!("/connections/{id}");
    let reply = admin.put(&path, json!({"name": "main", "settings": elsewhere})).await;
    reply.refused(StatusCode::UNPROCESSABLE_ENTITY, "enter the password again");
    admin.put(&path, json!({"name": "renamed", "settings": postgres_settings()})).await.ok();
    admin.post(&format!("{path}/test"), Value::Null).await.ok();

    // SQLite files on the server must be inside an allowed folder, even through a link.
    let make = |path: &std::path::Path| {
        let db = rusqlite::Connection::open(path).unwrap();
        db.execute_batch("CREATE TABLE t (a INTEGER); INSERT INTO t VALUES (7);").unwrap();
    };
    let (inside, outside) = (server.dir.join("allowed/in.db"), server.dir.join("out.db"));
    make(&inside);
    make(&outside);
    let link = server.dir.join("allowed/link.db");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let sneaky = server.dir.join("allowed/../out.db");
    let sqlite = |path: &std::path::Path| json!({"name": "lite", "settings": {"type": "sqlite", "path": path}});
    for path in [&outside, &link, &sneaky] {
        let reply = admin.post("/connections", sqlite(path)).await;
        reply.refused(StatusCode::UNPROCESSABLE_ENTITY, "outside the folders");
    }
    let on_server = text(&admin.post("/connections", sqlite(&inside)).await.ok());
    let file = admin.upload(&folder, "up.db", &std::fs::read(&inside).unwrap()).await.ok();
    let form = json!({"name": "up", "settings": {"type": "sqlite_file", "file": file}});
    let uploaded = text(&admin.post("/connections", form).await.ok());
    for id in [on_server, uploaded] {
        admin.post(&format!("/connections/{id}/test"), Value::Null).await.ok();
        let data = json!([{"name": "t", "source": {"type": "query", "connection": id, "sql": "SELECT a FROM t"}}]);
        let form = json!({"definition": report("L", data), "dataset": "t"});
        assert_eq!(admin.post("/draft/data", form).await.ok()["rows"], json!([[7]]));
    }
    let used = admin.call("DELETE", &format!("/files/{}", text(&file)), Value::Null).await;
    used.refused(StatusCode::CONFLICT, "still used by \"up\"");

    // Uploaded rows, with a column type chosen in the report.
    let csv = text(&admin.upload(&folder, "prices.csv", b"item,price\nA,1.50\nB,2\n").await.ok());
    let data = json!([{"name": "p", "source": {"type": "file", "id": csv},
        "column_types": [{"name": "price", "type": "text"}]}]);
    let sample = json!({"definition": report("P", data), "dataset": "p"});
    let sample = admin.post("/draft/data", sample).await.ok();
    assert_eq!(sample["rows"], json!([["A", "1.50"], ["B", "2"]]));
    assert_eq!(sample["row_count"], 2);

    let content = admin.get(&format!("/files/{csv}")).await;
    assert_eq!(content.bytes, b"item,price\nA,1.50\nB,2\n");
    let disposition = content.headers[header::CONTENT_DISPOSITION].to_str().unwrap();
    assert!(disposition.starts_with("attachment"), "{disposition}");
    assert_eq!(content.headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    for (name, bytes) in [("page.html", &b"<script>"[..]), ("fake.png", b"\x89PNG nonsense")] {
        let reply = admin.upload(&folder, name, bytes).await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY, "{name}");
    }
    admin.call("DELETE", &format!("/files/{csv}"), Value::Null).await.ok();
    assert!(!server.dir.join("data/files").join(&csv).exists());
}

#[tokio::test]
async fn importing_from_ssrs() {
    let server = Server::new("importing").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let coder = server.user("coder", Role::Designer, true).await;
    let designer = server.user("designer", Role::Designer, false).await;
    let viewer = server.user("viewer", Role::Viewer, false).await;
    let folder = folder(&admin, "Sales", &[(&coder, "edit")]).await;
    let rdl = include_bytes!("../../../fixtures/rdl/sales.rdl");

    assert_eq!(viewer.import("a.rdl", rdl).await.status, StatusCode::FORBIDDEN);
    assert_eq!(designer.import("a.rdl", rdl).await.status, StatusCode::FORBIDDEN);
    let refused = coder.import("a.rdl", b"<html />").await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(refused.bytes.starts_with(b"{\"error\":\"this is not a report"));

    // A shared dataset comes along with a report, and there is one report at a time.
    let rsd: &[u8] = b"<SharedDataSet><DataSet Name=\"\" /></SharedDataSet>";
    for files in [vec![("a.rsd", rsd)], vec![("a.rdl", rdl.as_slice()), ("b.rdl", rdl)]] {
        let refused = coder.import_all(&files).await;
        assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(String::from_utf8_lossy(&refused.bytes).contains("(.rsd)"));
    }
    let both = coder.import_all(&[("Other.RSD", rsd), ("Sales.rdl", rdl)]).await.ok();
    assert_eq!(both["report"]["name"], "Sales");

    let made = coder.import("Sales by region.rdl", rdl).await.ok();
    assert_eq!(made["report"]["name"], "Sales by region");
    assert_eq!(
        made["data_sources"],
        json!([{"name": "Shop", "provider": "SQL", "datasets": ["Sales"]}])
    );
    assert!(!made.to_string().contains("do-not-show"));
    assert!(admin.get(&format!("/folders/{folder}")).await.ok()["reports"] == json!([]));

    // It can be kept before a connection is chosen, but shows no data.
    let mut definition = made["report"].clone();
    let form = json!({"folder_id": folder, "definition": definition});
    let id = text(&coder.post("/reports", form).await.ok());
    let params = json!({"From": "2026-01-01", "Region": ["North", "South"]});
    let draft = json!({"report_id": id, "definition": definition, "params": params});
    let run = text(&coder.post("/draft/runs", draft).await.ok());
    let ended = coder.wait(json!(run)).await;
    assert!(ended.to_string().contains("no connection has been chosen"), "{ended}");

    // The same with a connection, and a query for PostgreSQL.
    let allowed = connection(&admin, &[&coder]).await;
    definition["datasets"][0]["source"] = json!({"type": "query", "connection": allowed, "sql":
        "SELECT r AS region, :From::date + n AS sold, 'Lamp' AS product, n AS qty, 1.50 AS price
         FROM unnest(ARRAY['North', 'East']) r, generate_series(1, 3) n WHERE r = ANY(:Region)"});
    let draft =
        json!({"report_id": id, "definition": definition, "params": params, "format": "csv"});
    let run = text(&coder.post("/draft/runs", draft).await.ok());
    let ended = coder.wait(json!(run)).await;
    assert_eq!(ended["status"], "done", "{ended}");
    let file = coder.get(&format!("/runs/{run}/file")).await;
    let csv = String::from_utf8(file.bytes).unwrap();
    assert!(csv.contains("2026-01-04") && csv.contains("9.00") && !csv.contains("East"), "{csv}");
}

/// SSRS has one type for dates with and without a time.
#[tokio::test]
async fn dates_from_ssrs_keep_their_time() {
    let server = Server::new("ssrs_dates").await;
    let coder = server.user("coder", Role::Designer, true).await;
    let parameter = |name: &str, value: &str| {
        format!(
            "<ReportParameter Name=\"{name}\"><DataType>DateTime</DataType><Prompt>x</Prompt>\
             <DefaultValue><Values><Value>{value}</Value></Values></DefaultValue></ReportParameter>"
        )
    };
    let parameters = [
        parameter("Exact", "2026-01-31T14:30:00"),
        parameter("American", "1/31/2026 2:30:00 PM"),
        parameter("Now", "=Now()"),
        parameter("Earlier", "=DateAdd(\"h\", -6, Today())"),
        parameter("Day", "=Today()"),
        parameter("Midnight", "2026-01-31T00:00:00"),
    ];
    let shown = |name: &str| {
        format!(
            "<Textbox Name=\"T{name}\"><Paragraphs><Paragraph><TextRuns><TextRun><Value>\
             =Parameters!{name}.Value</Value><Style><Format>yyyy-MM-dd HH:mm</Format></Style></TextRun>\
             </TextRuns></Paragraph></Paragraphs></Textbox>"
        )
    };
    let rdl = format!(
        "<Report xmlns=\"http://schemas.microsoft.com/sqlserver/reporting/2008/01/reportdefinition\"><Body>\
         <ReportItems>{}{}</ReportItems></Body><ReportParameters>{}</ReportParameters></Report>",
        shown("Exact"),
        shown("American"),
        parameters.concat()
    );
    let made = coder.import("Dates.rdl", rdl.as_bytes()).await.ok();
    let types: Vec<_> =
        made["report"]["parameters"].as_array().unwrap().iter().map(|p| text(&p["type"])).collect();
    assert_eq!(types, ["date_time", "date_time", "date_time", "date_time", "date", "date"]);
    let notes = made["notes"].as_array().unwrap();
    let about = notes.iter().find(|n| text(&n["message"]).contains("the day only")).unwrap();
    assert_eq!(about["items"], json!(["Day", "Midnight"]));

    let draft = json!({"definition": made["report"]});
    let prompts = coder.post("/draft/prompts", draft.clone()).await.ok();
    let defaults: Vec<_> =
        prompts.as_array().unwrap().iter().map(|p| p["default"].to_string()).collect();
    assert_eq!(defaults[0], "\"2026-01-31 14:30:00\"");
    assert_eq!(defaults[1], defaults[0]);
    // With a time, and without one.
    assert!(defaults[2].contains(':') && defaults[3].ends_with(" 18:00:00\""), "{defaults:?}");
    assert!(!defaults[4].contains(':') && defaults[5] == "\"2026-01-31\"", "{defaults:?}");
    let run = coder.post("/draft/runs", draft).await.ok();
    let ended = coder.wait(run).await;
    assert_eq!((&ended["status"], &ended["warnings"]), (&json!("done"), &json!([])), "{ended}");
}

/// People copy these, so they have to work as they are.
#[tokio::test]
async fn examples_of_the_user_guide() {
    let server = Server::new("guide").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let guide = include_str!("../../../docs/user-guide.md");
    let blocks = guide.split("```rust\n").skip(1).filter_map(|rest| rest.split("```").next());
    let scripts: Vec<_> = blocks.filter(|code| code.contains("fn layout(")).collect();
    assert_eq!(scripts.len(), 4);
    for script in scripts {
        let definition = scripted("Example", script);
        assert_eq!(admin.post("/draft/check", definition.clone()).await.ok(), json!([]));
        for params in [json!({}), json!({"show": "Chart"})] {
            if params != json!({}) && !script.contains("name: \"show\"") {
                continue;
            }
            let draft = json!({"definition": definition, "params": params});
            let run = admin.post("/draft/runs", draft).await.ok();
            let run = admin.wait(run).await;
            let outcome = (&run["status"], &run["warnings"]);
            assert_eq!(outcome, (&json!("done"), &json!([])), "{run}\n{script}");
        }
    }
}
