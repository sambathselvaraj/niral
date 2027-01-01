//! Reports shown inside others: who may do it, who sees them, and what may be given to them.

mod common;

use axum::http::StatusCode;
use common::*;
use reporter_server::auth::Role;
use serde_json::{Value, json};

const FORBIDDEN: StatusCode = StatusCode::FORBIDDEN;
const INVALID: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;

/// One line: who it is for, and a number.
fn inner(connection: &str) -> Value {
    let sql = "SELECT :who::text || ' ' || coalesce(:n::text, 'none') AS line";
    let source = json!({"type": "query", "connection": connection, "sql": sql});
    let mut inner = report("Inner", json!([{"name": "lines", "source": source}]));
    inner["parameters"] = json!([
        {"name": "who", "type": "text", "required": true, "hidden": true,
         "default": "=globals.username"},
        {"name": "n", "type": "integer", "label": "Number", "default": 7},
    ]);
    inner["body"]["items"] = json!([{"type": "tablix", "name": "T", "x": 0, "y": 0,
        "width": 20000, "height": 6000, "dataset": "lines", "columns": [20000],
        "row_groups": [{"group": {"name": "Row"}}],
        "rows": [{"height": 6000, "cells": [{"content": {"type": "text", "text": "=fields.line"}}]}]}]);
    inner
}

fn outer(inner: &str, parameters: Value) -> Value {
    let mut outer = report("Outer", json!([]));
    outer["parameters"] = json!([{"name": "asked", "type": "integer", "default": 1}]);
    outer["body"]["items"] = json!([{"type": "subreport", "name": "Sub", "x": 0, "y": 0,
        "width": 50000, "height": 10000, "report": inner, "parameters": parameters}]);
    outer
}

struct Place {
    server: Server,
    admin: Client,
    /// Can change the inner report and the outer one.
    insider: Client,
    /// Can run the inner report, and change the outer one.
    lender: Client,
    /// Cannot see the inner report, but can change the outer one.
    outsider: Client,
    /// Can run the outer one only.
    viewer: Client,
    folder: String,
    inner: String,
    connection: String,
}

impl Place {
    async fn new(name: &str) -> Self {
        let server = Server::new(name).await;
        let admin = server.user("admin", Role::Admin, true).await;
        let insider = server.user("insider", Role::Designer, false).await;
        let lender = server.user("lender", Role::Designer, true).await;
        let outsider = server.user("outsider", Role::Designer, true).await;
        let viewer = server.user("viewer", Role::Viewer, false).await;
        let private = folder(&admin, "Private", &[(&insider, "edit"), (&lender, "view")]).await;
        let people =
            [(&insider, "edit"), (&lender, "edit"), (&outsider, "edit"), (&viewer, "view")];
        let folder = folder(&admin, "Open", &people).await;
        let connection = connection(&admin, &[]).await;
        let form = json!({"folder_id": private, "definition": inner(&connection)});
        let id = text(&admin.post("/reports", form).await.ok());
        publish(&admin, &id, json!(1)).await;
        Place { server, admin, insider, lender, outsider, viewer, folder, inner: id, connection }
    }

    async fn create(&self, client: &Client, definition: Value) -> Reply {
        client.post("/reports", json!({"folder_id": self.folder, "definition": definition})).await
    }

    /// What is in the file, or what went wrong.
    async fn run(&self, client: &Client, id: &str, params: Value) -> String {
        let form = json!({"params": params, "format": "csv"});
        let run = client.post(&format!("/reports/{id}/runs"), form).await.ok();
        self.result(client, run).await
    }

    async fn result(&self, client: &Client, run: Value) -> String {
        let run = client.wait(run).await;
        if run["status"] != "done" {
            return format!("{} {}", run["error"], run["problems"]);
        }
        let file = client.get(&format!("/runs/{}/file", text(&run["id"]))).await;
        String::from_utf8(file.bytes).unwrap().trim_start_matches('\u{feff}').trim().to_owned()
    }
}

async fn publish(client: &Client, id: &str, version: Value) {
    client.put(&format!("/reports/{id}/published"), json!({"version": version})).await.ok();
}

fn version(base: i32, definition: &Value) -> Value {
    json!({"base_version": base, "definition": definition})
}

#[tokio::test]
async fn who_sees_a_report_inside_another() {
    let p = Place::new("sub_access").await;
    let definition = outer(&p.inner, json!({"N": "=params.asked + 1"}));
    // Only somebody who can run it may put it into another one.
    p.create(&p.outsider, definition.clone()).await.refused(INVALID, "you cannot see");
    let draft = json!({"definition": definition});
    p.outsider.post("/draft/runs", draft).await.refused(INVALID, "you cannot see");
    let id = text(&p.create(&p.lender, definition.clone()).await.ok());
    publish(&p.admin, &id, json!(1)).await;

    // From then on, everybody who can run the outer one sees it, as themselves.
    assert_eq!(
        p.viewer.get(&format!("/reports/{}/prompts", p.inner)).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(p.run(&p.viewer, &id, json!({"asked": 4})).await, "viewer 5");
    assert_eq!(p.run(&p.lender, &id, json!({})).await, "lender 2");
    let pages = p.viewer.post(&format!("/reports/{id}/runs"), json!({})).await.ok();
    assert_eq!(p.viewer.wait(pages).await["pages"], 1);

    // What was approved stays when somebody else changes the rest.
    let mut changed = definition.clone();
    changed["body"]["items"][0]["height"] = json!(20000);
    p.outsider.put(&format!("/reports/{id}"), version(1, &changed)).await.ok();

    // It is not deleted while it is used, and its state is explained.
    let path = format!("/reports/{}", p.inner);
    p.admin.call("DELETE", &path, Value::Null).await.refused(StatusCode::CONFLICT, "Outer");
    publish(&p.admin, &p.inner, Value::Null).await;
    let failed = p.run(&p.viewer, &id, json!({})).await;
    assert!(failed.contains("Sub: the report \\\"Inner\\\" is not published"), "{failed}");
}

#[tokio::test]
async fn hidden_parameters_of_a_report_inside_another() {
    let p = Place::new("sub_hidden").await;
    let names = async |client: &Client| {
        let takes = client.get(&format!("/reports/{}/as-subreport", p.inner)).await.ok();
        takes["parameters"].as_array().unwrap().iter().map(|t| text(&t["name"])).collect::<Vec<_>>()
    };
    assert_eq!(
        (names(&p.lender).await, names(&p.insider).await),
        (vec!["n".into()], vec!["who".into(), "n".into()])
    );

    let with = |who: &str| outer(&p.inner, json!({"who": who}));
    let message = "is a hidden parameter of another report";
    p.create(&p.lender, with("boss")).await.refused(FORBIDDEN, message);
    // Saying that it is allowed does not help.
    let mut forged = with("boss");
    forged["trusted"] = json!([p.inner]);
    p.create(&p.lender, forged.clone()).await.refused(FORBIDDEN, message);
    p.lender.post("/draft/runs", json!({"definition": forged})).await.refused(FORBIDDEN, message);

    let id = text(&p.create(&p.insider, with("boss")).await.ok());
    publish(&p.admin, &id, json!(1)).await;
    assert_eq!(p.run(&p.viewer, &id, json!({})).await, "boss 7");
    let path = format!("/reports/{id}");
    let opened = p.lender.get(&path).await.ok();
    assert_eq!(opened["definition"].get("trusted"), None);

    // Others can move it and add to the report, but not change what goes to it.
    let mut moved = with("boss");
    moved["body"]["items"][0]["y"] = json!(9000);
    moved["body"]["items"].as_array_mut().unwrap().push(json!({"type": "text", "name": "Title",
        "x": 0, "y": 0, "width": 50000, "height": 6000, "text": "Title"}));
    p.lender.put(&path, version(1, &moved)).await.ok();
    publish(&p.admin, &id, json!(2)).await;
    assert_eq!(p.run(&p.viewer, &id, json!({})).await, "boss 7");
    let mut other = moved.clone();
    other["body"]["items"][0]["parameters"]["who"] = json!("=globals.user");
    let mut input = moved.clone();
    input["parameters"][0]["default"] = json!(2);
    for definition in [other, input] {
        p.lender.put(&path, version(2, &definition)).await.refused(FORBIDDEN, message);
    }

    // The name of the report may change, unless it is what goes to the other one.
    let renamed = async |who: &str, name: &str| {
        let mut definition = with(who);
        definition["name"] = json!(name);
        let id = text(&p.create(&p.insider, definition.clone()).await.ok());
        definition["name"] = json!(format!("{name} 2"));
        p.lender.put(&format!("/reports/{id}"), version(1, &definition)).await
    };
    renamed("boss", "Plain").await.ok();
    renamed("=globals.report_name", "anna").await.refused(FORBIDDEN, message);

    // What is hidden later can no longer be set by somebody who could not do it now.
    let mut second = outer(&p.inner, json!({"n": "3"}));
    second["name"] = json!("Second");
    let id = text(&p.create(&p.lender, second).await.ok());
    publish(&p.admin, &id, json!(1)).await;
    assert_eq!(p.run(&p.viewer, &id, json!({})).await, "viewer 3");
    let mut changed = inner(&p.connection);
    changed["parameters"][1]["hidden"] = json!(true);
    p.admin.put(&format!("/reports/{}", p.inner), version(1, &changed)).await.ok();
    publish(&p.admin, &p.inner, json!(2)).await;
    let failed = p.run(&p.viewer, &id, json!({})).await;
    assert!(failed.contains("is hidden"), "{failed}");
}

#[tokio::test]
async fn values_for_a_report_inside_another() {
    let p = Place::new("sub_values").await;
    let run = async |parameters: Value| {
        let draft = json!({"definition": outer(&p.inner, parameters), "format": "csv"});
        p.result(&p.lender, p.lender.post("/draft/runs", draft).await.ok()).await
    };
    assert_eq!(run(json!({})).await, "lender 7");
    // The default could show more than somebody meant who gave it nothing.
    assert_eq!(run(json!({"n": "=()"})).await, "lender none");
    for (parameters, message) in [
        (json!({"n": "x"}), "is not a whole number"),
        (json!({"m": "1"}), "has no parameter"),
        (json!({"n": "=[1, 2]"}), "Sub, n"),
    ] {
        let failed = run(parameters).await;
        assert!(failed.contains(message), "{failed}");
    }

    // A script shows only reports whose id can be read in it.
    let script = |id: &str| {
        format!(
            "fn layout(report, params, data) {{ report.body.add(#{{ type: \"subreport\", \
             width: mm(50), height: mm(10), report: {id}, parameters: #{{ n: 2 + 3 }} }}); }}"
        )
    };
    let mut scripted = report("Scripted", json!([]));
    scripted["design"] = json!(script(&format!("\"{}\"", p.inner)));
    p.create(&p.outsider, scripted.clone()).await.refused(INVALID, "you cannot see");
    let id = text(&p.create(&p.lender, scripted.clone()).await.ok());
    publish(&p.admin, &id, json!(1)).await;
    assert_eq!(p.run(&p.viewer, &id, json!({})).await, "viewer 5");
    let (start, end) = p.inner.split_at(10);
    scripted["design"] = json!(script(&format!("\"{start}\" + \"{end}\"")));
    let draft = json!({"definition": scripted, "format": "csv"});
    let run = p.outsider.post("/draft/runs", draft).await.ok();
    let failed = p.result(&p.outsider, run).await;
    assert!(failed.contains("whose id is written in it"), "{failed}");

    // A report that contains itself ends with a message.
    let id = text(&p.create(&p.lender, outer(&p.inner, json!({}))).await.ok());
    let path = format!("/reports/{id}");
    p.lender.put(&path, version(1, &outer(&id, json!({})))).await.ok();
    publish(&p.admin, &id, json!(2)).await;
    let failed = p.run(&p.viewer, &id, json!({})).await;
    assert!(failed.contains("too deeply"), "{failed}");
    p.admin.call("DELETE", &path, Value::Null).await.ok();
}

#[tokio::test]
async fn importing_finds_the_report_inside() {
    let p = Place::new("sub_import").await;
    let rdl = "<Report xmlns=\"http://schemas.microsoft.com/sqlserver/reporting/2008/01/reportdefinition\">\
        <Body><ReportItems><Subreport Name=\"S\"><ReportName>/A/inner</ReportName></Subreport>\
        </ReportItems></Body></Report>";
    for (client, found) in [(&p.lender, p.inner.as_str()), (&p.outsider, "")] {
        let made = client.import("R.rdl", rdl.as_bytes()).await.ok();
        assert_eq!(made["report"]["body"]["items"][0]["report"], found);
        assert_eq!(made["notes"][0]["must_fix"], json!(found.is_empty()));
    }
    assert!(p.server.app.config.data_dir.exists());
}
