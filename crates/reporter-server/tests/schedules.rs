//! Scheduled reports, sent to a mail server that lives inside the test.

mod common;

use axum::extract::{Form, Path, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::{DateTime, TimeDelta, Utc};
use common::*;
use reporter_server::auth::Role;
use reporter_server::config::Config;
use reporter_server::mail::Security;
use reporter_server::microsoft::Places;
use reporter_server::schedules::tick;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

#[derive(Default)]
struct Inbox {
    /// Who each message was for, and the message.
    mails: Mutex<Vec<(String, String)>>,
    delayed: Mutex<HashSet<String>>,
    /// Puts everybody off, as a server with trouble of its own does.
    away: AtomicBool,
    /// Lets the message to `slow@` go on.
    go_on: Notify,
    /// How people signed in, and the only way that is right, if there is one.
    sign_ins: Mutex<Vec<String>>,
    right: Mutex<Option<String>>,
}

impl Inbox {
    fn to(&self) -> Vec<String> {
        let mut to: Vec<_> = self.mails.lock().unwrap().iter().map(|(to, _)| to.clone()).collect();
        to.sort();
        to
    }

    fn take(&self) -> Vec<(String, String)> {
        std::mem::take(&mut self.mails.lock().unwrap())
    }
}

/// Refuses `bad@` for good, and `busy@` the first time. `slow@` waits for the test.
async fn talk(stream: TcpStream, inbox: Arc<Inbox>) -> std::io::Result<()> {
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    write.write_all(b"220 test\r\n").await?;
    let mut to = String::new();
    while let Some(line) = lines.next_line().await? {
        let command = line.to_uppercase();
        let reply = if command.starts_with("EHLO") {
            "250-test\r\n250-AUTH XOAUTH2\r\n250 8BITMIME"
        } else if command.starts_with("AUTH XOAUTH2 ") {
            let given = String::from_utf8(STANDARD.decode(&line[13..]).unwrap()).unwrap();
            let right = inbox.right.lock().unwrap().as_ref().is_none_or(|r| *r == given);
            inbox.sign_ins.lock().unwrap().push(given);
            if right { "235 2.7.0 welcome" } else { "535 5.7.3 Authentication unsuccessful" }
        } else if command.starts_with("RCPT TO:") {
            to = line[9..].split('>').next().unwrap().to_owned();
            if to.starts_with("slow@") {
                inbox.go_on.notified().await;
            }
            if inbox.away.load(Ordering::SeqCst) {
                "450 come back later"
            } else if to.starts_with("bad@") {
                "550 no such person"
            } else if to.starts_with("busy@") && inbox.delayed.lock().unwrap().insert(to.clone()) {
                "451 come back later"
            } else {
                "250 ok"
            }
        } else if command == "DATA" {
            write.write_all(b"354 go on\r\n").await?;
            let mut mail = String::new();
            while let Some(line) = lines.next_line().await?.filter(|l| l != ".") {
                mail.push_str(&line);
                mail.push('\n');
            }
            inbox.mails.lock().unwrap().push((to.clone(), mail));
            "250 ok"
        } else if command == "QUIT" {
            write.write_all(b"221 bye\r\n").await?;
            break;
        } else {
            "250 ok"
        };
        write.write_all(format!("{reply}\r\n").as_bytes()).await?;
    }
    Ok(())
}

struct Setup {
    server: Server,
    inbox: Arc<Inbox>,
    admin: Client,
    owner: Client,
    folder: String,
    report: String,
    port: u16,
}

async fn setup(name: &str) -> Setup {
    setup_with(name, |_, _| {}).await
}

/// `change` gets the port of the mail server too.
async fn setup_with(name: &str, change: impl FnOnce(&mut Config, u16)) -> Setup {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let inbox = Arc::new(Inbox::default());
    let received = inbox.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(talk(stream, received.clone()));
        }
    });
    let server = Server::with(name, |config| change(config, port)).await;
    let admin = server.user("admin", Role::Admin, false).await;
    set_up_mail(&admin, true, mail_server(port), None).await.ok();
    let owner = server.user("owner", Role::Designer, false).await;
    let folder = folder(&admin, "Shared", &[(&owner, "manage")]).await;
    let mut definition = report("Umsätze Süd", json!([]));
    definition["parameters"] = json!([
        {"name": "day", "type": "date", "required": true, "default": "=today()"},
        {"name": "top", "type": "integer", "default": 3}]);
    let new = json!({"folder_id": folder, "definition": definition});
    let report = text(&owner.post("/reports", new).await.ok());
    owner.put(&format!("/reports/{report}/published"), json!({"version": 1})).await.ok();
    Setup { server, inbox, admin, owner, folder, report, port }
}

fn mail_server(port: u16) -> Value {
    json!({"host": "127.0.0.1", "port": port, "security": "none", "user": null,
           "from": "Reports <reports@example.com>", "domains": ["example.com"], "max_mb": 1,
           "microsoft": null})
}

/// What the page with the settings does.
async fn set_up_mail(by: &Client, enabled: bool, server: Value, password: Option<&str>) -> Reply {
    let revision = by.get("/mail/settings").await.ok()["revision"].clone();
    let form = json!({"enabled": enabled, "server": server, "password": password,
                      "revision": revision});
    by.put("/mail/settings", form).await
}

fn form(recipients: Value) -> Value {
    json!({"timing": {"on": {"every": "day"}, "time": "07:00", "time_zone": "UTC"},
           "format": "pdf", "recipients": recipients})
}

impl Setup {
    async fn add(&self, form: Value) -> String {
        text(&self.owner.post(&format!("/reports/{}/schedules", self.report), form).await.ok())
    }

    async fn state(&self) -> Value {
        self.owner.get("/schedules").await.ok()[0].clone()
    }

    async fn due(&self) -> DateTime<Utc> {
        text(&self.state().await["next_run_at"]).parse().unwrap()
    }

    /// Starts what is due and waits for it. Returns how many that were.
    async fn tick(&self, now: DateTime<Utc>) -> usize {
        let started = tick(&self.server.app, now).await.unwrap();
        let count = started.len();
        for work in started {
            work.await.unwrap();
        }
        count
    }
}

#[tokio::test]
async fn a_report_arrives_when_it_is_due() {
    let s = setup("due").await;
    let mut order = form(json!(["one@example.com", " Two@example.com ", "one@EXAMPLE.com"]));
    order["message"] = "Good morning".into();
    s.add(order).await;
    let due = s.due().await;
    assert_eq!(s.tick(due - TimeDelta::seconds(1)).await, 0);

    // Two servers, or two looks at the same time, must not send it twice.
    let app = &s.server.app;
    let (a, b) = tokio::join!(tick(app, due), tick(app, due));
    let started: Vec<_> = a.unwrap().into_iter().chain(b.unwrap()).collect();
    assert_eq!(started.len(), 1);
    for work in started {
        work.await.unwrap();
    }
    assert_eq!(s.inbox.to(), ["Two@example.com", "one@example.com"]);
    let state = s.state().await;
    assert_eq!((&state["last_status"], &state["last_error"]), (&json!("sent"), &json!(null)));
    assert_eq!(s.due().await, due + TimeDelta::days(1));

    let mails = s.inbox.take();
    let mail = &mails[0].1;
    assert!(!mail.contains(&mails[1].0), "nobody sees who else got it");
    let subject = mail.lines().find_map(|l| l.strip_prefix("Subject: ")).unwrap();
    let word = subject.strip_prefix("=?utf-8?b?").unwrap().strip_suffix("?=").unwrap();
    assert_eq!(STANDARD.decode(word).unwrap(), "Umsätze Süd".as_bytes());
    assert!(mail.contains("Message-ID: <") && mail.contains("@example.com>"));
    assert!(mail.contains("Good morning"));
    assert!(mail.contains("Ums%C3%A4tze%20S%C3%BCd.pdf"), "{}", &mail[..900]);
    let attached = mail.split("Content-Type: application/pdf").nth(1).unwrap();
    let encoded: String =
        attached.split("\n\n").nth(1).unwrap().split("--").next().unwrap().split('\n').collect();
    let run = s.owner.get("/runs").await.ok()[0].clone();
    let file = s.owner.get(&format!("/runs/{}/file", text(&run["id"]))).await.bytes;
    assert!(STANDARD.decode(encoded).unwrap() == file, "the attachment is the file of the run");

    // Ten days without the server are made up for once.
    assert_eq!(s.tick(due + TimeDelta::days(10)).await, 1);
    assert_eq!(s.due().await, due + TimeDelta::days(11));
    assert_eq!(s.inbox.take().len(), 2);
}

#[tokio::test]
async fn many_at_once_and_problems_with_mail() {
    let s = setup("many").await;
    for i in 0..7 {
        s.add(form(json!([format!("p{i}@example.com")]))).await;
    }
    let due = s.due().await;
    assert_eq!(s.tick(due).await, 7);
    assert_eq!(s.inbox.take().len(), 7);
    for schedule in s.owner.get("/schedules").await.ok().as_array().unwrap() {
        s.owner
            .call("DELETE", &format!("/schedules/{}", text(&schedule["id"])), json!(null))
            .await
            .ok();
    }

    // A passing problem is tried again, and a refused address does not stop the others.
    let people = json!(["bad@example.com", "busy@example.com", "ok@example.com"]);
    let id = s.add(form(people)).await;
    s.tick(due).await;
    assert_eq!(s.inbox.to(), ["busy@example.com", "ok@example.com"]);
    let state = s.state().await;
    assert_eq!(state["last_status"], "partial");
    let error = text(&state["last_error"]);
    assert!(error.contains("bad@example.com") && error.contains("no such person"), "{error}");
    assert!(!error.contains("busy"), "{error}");
    s.inbox.take();

    // It gives up on a schedule that never works.
    s.owner.put(&format!("/schedules/{id}"), form(json!(["bad@example.com"]))).await.ok();
    for day in 0..7 {
        assert_eq!(s.tick(due + TimeDelta::days(day)).await, usize::from(day < 5), "{day}");
    }
    let state = s.state().await;
    assert_eq!((&state["last_status"], &state["enabled"]), (&json!("failed"), &json!(false)));
    s.owner.put(&format!("/schedules/{id}/enabled"), json!(true)).await.ok();
    assert_eq!(s.state().await["enabled"], true);
}

#[tokio::test]
async fn rights_are_checked_every_time() {
    let s = setup("rights").await;
    let id = s.add(form(json!(["one@example.com"]))).await;
    let mut now = s.due().await;
    let mut fails = async |why: &str| {
        s.tick(now).await;
        now += TimeDelta::days(1);
        let state = s.admin.get("/schedules").await.ok()[0].clone();
        assert_eq!((&state["last_status"], &state["mine"]), (&json!("failed"), &json!(false)));
        assert!(text(&state["last_error"]).contains(why), "{state}");
        assert_eq!(s.inbox.take().len(), 0);
    };
    let give = |access: Value| invite(&s.admin, &s.folder, "user", &s.owner.id, access);
    give(json!("view")).await.ok();
    fails("no longer change").await;
    give(json!(null)).await.ok();
    fails("no longer change").await;
    give(json!("edit")).await.ok();
    s.admin.put(&format!("/reports/{}/published", s.report), json!({"version": null})).await.ok();
    fails("not published").await;
    s.admin.put(&format!("/reports/{}/published", s.report), json!({"version": 1})).await.ok();
    sqlx::query("UPDATE users SET disabled = true WHERE username = 'owner'")
        .execute(&s.server.app.db)
        .await
        .unwrap();
    fails("turned off").await;

    // An admin may stop it, but not run it in someone else's name.
    let path = format!("/schedules/{id}");
    let change = s.admin.put(&path, form(json!(["admin@example.com"]))).await;
    assert_eq!(change.status, StatusCode::NOT_FOUND);
    let send = s.admin.post(&format!("{path}/send"), json!(null)).await;
    assert_eq!(send.status, StatusCode::NOT_FOUND);
    s.admin.put(&format!("{path}/enabled"), json!(false)).await.ok();
    let start = s.admin.put(&format!("{path}/enabled"), json!(true)).await;
    assert_eq!(start.status, StatusCode::NOT_FOUND);
    s.admin.call("DELETE", &path, json!(null)).await.ok();
}

#[tokio::test]
async fn mistakes_are_refused_when_saving() {
    let s = setup("mistakes").await;
    let path = format!("/reports/{}/schedules", s.report);
    let with = |field: &str, value: Value| {
        let mut form = form(json!(["one@example.com"]));
        form[field] = value;
        form
    };
    let weekly = json!({"on": {"every": "week", "days": []}, "time": "07:00", "time_zone": "UTC"});
    for (form, message) in [
        (with("recipients", json!([])), "1 to 20"),
        (with("recipients", json!(["one"])), "not an email address"),
        (with("recipients", json!(["one@example.com\r\nBcc: x@evil.org"])), "not an email address"),
        (with("recipients", json!(["x@evil.org"])), "may not be sent to evil.org"),
        (with("timing", weekly), "at least one day"),
        (with("params", json!({"top": "many"})), "not a whole number"),
        (with("params", json!({"other": 1})), "no parameter with this name"),
        (with("subject", json!("x".repeat(201))), "too long"),
    ] {
        let reply = s.owner.post(&path, form).await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY, "{message}");
        assert!(String::from_utf8_lossy(&reply.bytes).contains(message), "{}", reply.json());
    }
    // A line break cannot start a new header.
    let id = s.add(with("subject", json!("Hello\r\nBcc: x@evil.org"))).await;
    s.owner.post(&format!("/schedules/{id}/send"), json!(null)).await.ok();
    for _ in 0..200 {
        if s.state().await["last_status"] != "running" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(s.state().await["last_status"], "sent", "{}", s.state().await);
    let mails = s.inbox.take();
    assert!(!mails[0].1.lines().any(|l| l.starts_with("Bcc")), "{}", &mails[0].1[..600]);
    // Sending by hand leaves the plan alone.
    assert_eq!(s.state().await["enabled"], true);

    // What was under way when the server stopped is not sent again.
    sqlx::query("UPDATE schedules SET last_status = 'running'")
        .execute(&s.server.app.db)
        .await
        .unwrap();
    s.server.app.fail_interrupted_runs().await.unwrap();
    assert!(text(&s.state().await["last_error"]).contains("server stopped"));

    let draft = json!({"folder_id": s.folder, "definition": report("Draft", json!([]))});
    let draft = text(&s.owner.post("/reports", draft).await.ok());
    let path = format!("/reports/{draft}/schedules");
    let reply = s.owner.post(&path, form(json!(["one@example.com"]))).await;
    reply.refused(StatusCode::UNPROCESSABLE_ENTITY, "publish the report");
}

/// The script runs without anybody there, and with the rights of an owner who may not write one.
#[tokio::test]
async fn a_report_made_by_a_script_is_sent() {
    let s = setup("by_script").await;
    let design =
        "report.add_parameter(#{ name: \"day\", type: \"date\", \"default\": expr(\"today()\") });
        fn layout(report, params, data) {
            report.body.add(#{ type: \"text\", text: params.day, width: mm(50), height: mm(6) });
        }";
    let definition = json!({"schema_version": 1, "name": "R", "body": {}, "design": design});
    let path = format!("/reports/{}", s.report);
    s.admin.put(&path, json!({"base_version": 1, "definition": definition})).await.ok();
    s.owner.put(&format!("{path}/published"), json!({"version": 2})).await.ok();
    s.add(form(json!(["one@example.com"]))).await;
    assert_eq!(s.tick(s.due().await).await, 1);
    assert_eq!(s.inbox.to(), ["one@example.com"]);
    assert_eq!(s.state().await["last_status"], "sent");
}

#[tokio::test]
async fn admins_set_up_the_mail_server() {
    const WRONG: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;
    let s = setup("mail_settings").await;
    s.add(form(json!(["one@example.com"]))).await;
    let due = s.due().await;
    let info = async || s.owner.get("/mail").await.ok();
    assert_eq!(info().await, json!({"available": true, "domains": ["example.com"]}));

    // While email is off, what is due waits and does not count as a failure.
    set_up_mail(&s.admin, false, mail_server(s.port), None).await.ok();
    assert_eq!(info().await, json!({"available": false, "domains": []}));
    assert_eq!(s.tick(due).await, 0);
    let state = s.state().await;
    assert_eq!((s.due().await, &state["last_status"]), (due, &json!(null)));
    let id = text(&state["id"]);
    let send = s.owner.post(&format!("/schedules/{id}/send"), json!(null)).await;
    send.refused(WRONG, "not set up");

    // Changes count at once, without starting the server again.
    let mut changed = mail_server(s.port);
    changed["from"] = "Other <other@example.com>".into();
    set_up_mail(&s.admin, true, changed.clone(), None).await.ok();
    assert_eq!(s.tick(due).await, 1);
    assert!(s.inbox.take()[0].1.contains("other@example.com"));

    // A server that does not answer can only be saved turned off.
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
    let away = set_up_mail(&s.admin, true, mail_server(closed), None).await;
    away.refused(WRONG, "does not work with these settings");
    assert_eq!(s.admin.get("/mail/settings").await.ok()["server"], changed);
    set_up_mail(&s.admin, false, mail_server(closed), None).await.ok();
    set_up_mail(&s.admin, true, json!(null), None).await.refused(WRONG, "enter the mail server");

    // The password is stored encrypted, never shown, and only for the account it was entered for.
    let mut account = mail_server(s.port);
    account["user"] = "reports@example.com".into();
    let plain = set_up_mail(&s.admin, false, account.clone(), Some("pa55word")).await;
    plain.refused(WRONG, "unprotected");
    account["security"] = "starttls".into();
    let without = set_up_mail(&s.admin, false, account.clone(), None).await;
    without.refused(WRONG, "enter the password of the mail account");
    set_up_mail(&s.admin, false, account.clone(), Some("pa55word")).await.ok();
    let stored = async || -> Option<Vec<u8>> {
        let sql = "SELECT secret FROM mail_settings";
        sqlx::query_scalar(sql).fetch_one(&s.server.app.db).await.unwrap()
    };
    assert!(!String::from_utf8_lossy(&stored().await.unwrap()).contains("pa55word"));
    let shown = s.admin.get("/mail/settings").await;
    assert!(!String::from_utf8_lossy(&shown.bytes).contains("pa55word"));
    let shown = shown.ok();
    assert_eq!((&shown["server"], &shown["secret_lost"]), (&account, &json!(false)));
    account["domains"] = json!([]);
    set_up_mail(&s.admin, false, account.clone(), None).await.ok();
    for (field, value) in
        [("host", json!("evil.example")), ("port", json!(2525)), ("user", json!("other"))]
    {
        let mut moved = account.clone();
        moved[field] = value;
        let reply = set_up_mail(&s.admin, false, moved, None).await;
        reply.refused(WRONG, "again, because the stored one");
    }
    // This server offers no encryption, so the password must not go there.
    let unsafe_server = set_up_mail(&s.admin, true, account.clone(), None).await;
    unsafe_server.refused(WRONG, "does not work with these settings");

    // Nobody overwrites what someone else just saved.
    let old = json!({"enabled": false, "server": null, "revision": shown["revision"]});
    let reply = s.admin.put("/mail/settings", old).await;
    reply.refused(StatusCode::CONFLICT, "someone else");

    // With another key the password is lost, and has to be entered again.
    sqlx::query("UPDATE mail_settings SET enabled = true, secret = 'nonsense'")
        .execute(&s.server.app.db)
        .await
        .unwrap();
    assert_eq!(s.admin.get("/mail/settings").await.ok()["secret_lost"], true);
    assert_eq!(info().await["available"], false);
    set_up_mail(&s.admin, false, account, None).await.refused(WRONG, "cannot be read");
    set_up_mail(&s.admin, false, json!(null), None).await.ok();
    assert_eq!(stored().await, None);
}

const ORDERS: [[&str; 2]; 4] =
    [["north", "n-1"], ["south", "s-1"], ["north", "n-2"], ["west", "w-1"]];

/// Shows the orders of one customer, and those of everybody when none is given.
fn statement(people: Value) -> Value {
    let columns = |names: [&str; 2]| names.map(|name| json!({"name": name, "type": "text"}));
    let mut statement = report(
        "Statement",
        json!([
        {"name": "people", "source": {"type": "manual", "rows": people,
            "columns": columns(["mail", "customer"])}},
        {"name": "orders", "source": {"type": "manual", "rows": ORDERS,
            "columns": columns(["customer", "number"])}}]),
    );
    statement["parameters"] = json!([
        {"name": "customer", "type": "text", "default": "all"},
        {"name": "top", "type": "integer", "default": 3}]);
    statement["body"]["items"] = json!([{"type": "tablix", "name": "T", "x": 0, "y": 0,
        "width": 20000, "height": 6000, "dataset": "orders", "columns": [20000],
        "filter": "params.customer == \"all\" || fields.customer == params.customer",
        "row_groups": [{"group": {"name": "Row"}}],
        "rows": [{"height": 6000, "cells": [
            {"content": {"type": "text", "text": "=fields.number"}}]}]}]);
    statement
}

fn copies() -> Value {
    let mut form = form(json!([]));
    form["format"] = "csv".into();
    form["copies"] = json!({"dataset": "people", "address": "mail",
                            "params": {"customer": "customer"}});
    form
}

/// Who got which orders.
fn received(inbox: &Inbox) -> Vec<(String, String)> {
    let content = |mail: &str| {
        let attached = mail.split("Content-Type: text/csv").nth(1).unwrap();
        let encoded = attached.split("\n\n").nth(1).unwrap().split("--").next().unwrap();
        let bytes = STANDARD.decode(encoded.replace('\n', "")).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        text.trim_start_matches('\u{feff}').split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let mut got: Vec<_> = inbox.take().into_iter().map(|(to, mail)| (to, content(&mail))).collect();
    got.sort();
    got
}

fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    expected.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect()
}

impl Setup {
    /// Publishes the statement with these people on its list.
    async fn people(&self, people: Value) {
        let path = format!("/reports/{}", self.report);
        let version = self.owner.get(&path).await.ok()["latest_version"].clone();
        let form = json!({"base_version": version, "definition": statement(people)});
        self.owner.put(&path, form).await.ok();
        let version = version.as_i64().unwrap() + 1;
        self.owner.put(&format!("{path}/published"), json!({"version": version})).await.ok();
    }

    /// The addresses and how far each got.
    async fn log(&self, id: &str) -> Vec<(String, String)> {
        let log = self.owner.get(&format!("/schedules/{id}/deliveries")).await.ok();
        let of = |d: &Value| (text(&d["address"]), text(&d["status"]));
        log.as_array().unwrap().iter().map(of).collect()
    }

    async fn until(&self, done: impl AsyncFn() -> bool) {
        for _ in 0..400 {
            if done().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("it never happened: {}", self.state().await);
    }

    async fn finished(&self) {
        self.until(async || self.state().await["last_status"] != "running").await;
    }
}

#[tokio::test]
async fn everyone_gets_only_their_own_copy() {
    let s = setup("own_copy").await;
    s.people(json!([
        ["n@example.com", "north"],
        [" S@example.com ", "south"],
        ["n@EXAMPLE.com", "north"],
        ["n@example.com", "west"],
        ["bad@example.com", "west"]
    ]))
    .await;

    // What will be sent can be looked at first, and tried out on oneself.
    let names = s.owner.get(&format!("/reports/{}/datasets", s.report)).await.ok();
    assert_eq!(names, json!(["people", "orders"]));
    let path = format!("/reports/{}/copies", s.report);
    let start = json!({"copies": {"dataset": "people", "address": "", "params": {}}});
    let list = s.owner.post(&path, start).await.ok();
    assert_eq!(list, json!({"columns": ["mail", "customer"], "copies": [], "problems": []}));
    let list = s.owner.post(&path, copies()).await.ok();
    assert_eq!(list["problems"], json!([]));
    let expected = [
        ("n@example.com", "north"),
        ("S@example.com", "south"),
        ("n@example.com", "west"),
        ("bad@example.com", "west"),
    ]
    .map(|(a, c)| json!({"address": a, "params": {"customer": c}}));
    assert_eq!(list["copies"], json!(expected));
    let mut test = copies();
    (test["to"], test["copy"]) = ("me@example.com".into(), 1.into());
    // The value for everybody does not win over the one from the list.
    test["params"] = json!({"customer": "all"});
    s.owner.post(&format!("{path}/test"), test.clone()).await.ok();
    assert!(s.inbox.mails.lock().unwrap()[0].1.contains("the copy for S@example.com"));
    assert_eq!(received(&s.inbox), pairs(&[("me@example.com", "s-1")]));
    for (field, value, why) in [
        ("to", json!("me@evil.org"), "may not be sent"),
        ("copy", json!(4), "the list has changed"),
    ] {
        let mut wrong = test.clone();
        wrong[field] = value;
        let reply = s.owner.post(&format!("{path}/test"), wrong).await;
        assert!(String::from_utf8_lossy(&reply.bytes).contains(why), "{}", reply.json());
    }

    let mut order = copies();
    order["params"] = json!({"customer": "all"});
    let id = s.add(order).await;
    assert_eq!(s.state().await["params"], json!({}));
    let due = s.due().await;
    assert_eq!(s.tick(due).await, 1);
    let own =
        pairs(&[("S@example.com", "s-1"), ("n@example.com", "n-1 n-2"), ("n@example.com", "w-1")]);
    assert_eq!(received(&s.inbox), own);
    let state = s.state().await;
    let counts = ["copies_sent", "copies_missed", "copies_waiting"].map(|c| state[c].clone());
    assert_eq!((&state["last_status"], counts), (&json!("partial"), [3, 1, 0].map(Value::from)));
    assert!(text(&state["last_error"]).contains("1 of 4"), "{state}");
    assert_eq!(s.owner.get("/runs").await.ok(), json!([]), "they would hide the person's own");

    // Trying again leaves those alone who have theirs.
    let retry = format!("/schedules/{id}/retry");
    s.owner.post(&retry, json!(null)).await.ok();
    s.finished().await;
    assert_eq!(received(&s.inbox), []);
    let log = s.log(&id).await;
    assert_eq!(log.iter().filter(|(_, status)| status == "sent").count(), 3);
    assert_eq!(log[3], ("bad@example.com".into(), "failed".into()));

    // The next time it is everybody's turn again, with the people of that day.
    s.people(json!([["w@example.com", "west"]])).await;
    s.tick(due + TimeDelta::days(1)).await;
    assert_eq!(received(&s.inbox), pairs(&[("w@example.com", "w-1")]));
    assert_eq!(s.log(&id).await, pairs(&[("w@example.com", "sent")]));
    s.owner.post(&retry, json!(null)).await.refused(StatusCode::CONFLICT, "nothing to send");

    // An empty list is nobody's fault.
    s.people(json!([])).await;
    s.tick(due + TimeDelta::days(2)).await;
    let state = s.state().await;
    assert_eq!((&state["last_status"], &state["copies_sent"]), (&json!("sent"), &json!(0)));
}

#[tokio::test]
async fn a_doubtful_list_stops_everything() {
    const WRONG: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;
    let s = setup("doubtful").await;
    let good = json!(["n@example.com", "north"]);
    s.people(json!([good])).await;
    let id = s.add(copies()).await;
    let mut now = s.due().await;
    let schedules = format!("/reports/{}/schedules", s.report);
    s.tick(now).await;
    assert_eq!(received(&s.inbox).len(), 1);
    let many: Vec<_> = (0..501).map(|i| json!([format!("p{i}@example.com"), "north"])).collect();
    for (people, why) in [
        // Without a value, the report would show the orders of everybody.
        (json!([good, ["x@example.com", null]]), "row 2, x@example.com: \"customer\" is empty"),
        (json!([good, ["x@example.com", "  "]]), "is empty"),
        (json!([good, [null, "south"]]), "row 2: there is no email address"),
        (json!([good, ["a@example.com; b@example.com", "south"]]), "not an email address"),
        (json!([good, ["x@evil.org", "south"]]), "may not be sent to evil.org"),
        (json!(many), "501 copies, and up to 500"),
    ] {
        s.people(people).await;
        s.owner.post(&schedules, copies()).await.refused(WRONG, why);
        // The people changed after it was saved.
        now += TimeDelta::days(1);
        s.owner.put(&format!("/schedules/{id}/enabled"), json!(true)).await.ok();
        sqlx::query("UPDATE schedules SET next_run_at = $1")
            .bind(now)
            .execute(&s.server.app.db)
            .await
            .unwrap();
        assert_eq!(s.tick(now).await, 1);
        let state = s.state().await;
        assert_eq!(state["last_status"], "failed");
        assert!(text(&state["last_error"]).contains(why), "{state}");
        assert_eq!((received(&s.inbox), s.log(&id).await), (vec![], vec![]));
    }

    s.people(json!([good])).await;
    let with = |copies_: Value| {
        let mut form = copies();
        form["copies"] = copies_;
        form
    };
    for (list, why) in [
        (json!({"dataset": "people", "address": "mail", "params": {}}), "everybody"),
        (
            json!({"dataset": "people", "address": "", "params": {"customer": "customer"}}),
            "email addresses",
        ),
        (
            json!({"dataset": "people", "address": "mail", "params": {"other": "customer"}}),
            "no parameter",
        ),
        (
            json!({"dataset": "people", "address": "post", "params": {"customer": "customer"}}),
            "no column",
        ),
        (
            json!({"dataset": "nobody", "address": "mail", "params": {"customer": "customer"}}),
            "no dataset",
        ),
        (
            json!({"dataset": "people", "address": "mail", "params": {"top": "customer"}}),
            "not a whole number",
        ),
    ] {
        s.owner.post(&schedules, with(list)).await.refused(WRONG, why);
    }

    // The list is data, and only for people who may design here.
    invite(&s.admin, &s.folder, "user", &s.owner.id, json!("view")).await.ok();
    for path in ["copies", "copies/test"] {
        let mut form = copies();
        (form["to"], form["copy"]) = ("me@example.com".into(), 0.into());
        let reply = s.owner.post(&format!("/reports/{}/{path}", s.report), form).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
    }
    let names = s.owner.get(&format!("/reports/{}/datasets", s.report)).await;
    assert_eq!(names.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn nobody_gets_a_copy_twice() {
    let s = setup("twice").await;
    let people = ["slow", "busy", "c", "d"].map(|n| json!([format!("{n}@example.com"), "north"]));
    s.people(json!(people)).await;
    let id = s.add(copies()).await;
    let (path, due) = (format!("/schedules/{id}"), s.due().await);
    let app = &s.server.app;
    let post = async |what: &str, body: Value| s.owner.post(&format!("{path}/{what}"), body).await;
    post("stop", json!(null)).await.refused(StatusCode::CONFLICT, "nothing left to stop");

    // Somebody notices a mistake while the first one is with the mail server.
    post("send", json!(null)).await.ok();
    s.until(async || s.log(&id).await.first().is_some_and(|(_, status)| status == "sending")).await;
    post("send", json!(null)).await.refused(StatusCode::CONFLICT, "being sent already");
    post("retry", json!(null)).await.refused(StatusCode::CONFLICT, "being sent already");
    assert_eq!(tick(app, due).await.unwrap().len(), 0, "it waits for the one under way");
    let change = s.owner.put(&path, copies()).await;
    change.refused(StatusCode::CONFLICT, "it is being sent");
    s.admin.post(&format!("{path}/stop"), json!(null)).await.ok();
    s.inbox.go_on.notify_one();
    s.finished().await;
    assert_eq!(s.inbox.to(), ["slow@example.com"]);
    assert_eq!(s.state().await["copies_missed"], 3);

    // The rest can still go out, also to somebody whose server is busy at first.
    post("retry", json!(null)).await.ok();
    s.finished().await;
    assert_eq!(s.inbox.to(), ["busy", "c", "d", "slow"].map(|n| format!("{n}@example.com")));
    assert_eq!(s.state().await["last_status"], "sent");
    s.inbox.take();

    // The server stops: one is done, one is under way, and two have not been tried.
    let sql = "UPDATE deliveries SET finished_at = NULL,
        status = (ARRAY['sent', 'sending', 'waiting', 'waiting'])[position + 1]";
    sqlx::query(sql).execute(&app.db).await.unwrap();
    sqlx::query("UPDATE schedules SET last_status = 'running'").execute(&app.db).await.unwrap();
    app.fail_interrupted_runs().await.unwrap();
    let states: Vec<_> = s.log(&id).await.into_iter().map(|(_, status)| status).collect();
    assert_eq!(states, ["sent", "unknown", "failed", "failed"]);
    post("retry", json!(null)).await.ok();
    s.finished().await;
    assert_eq!(s.inbox.to(), ["c@example.com", "d@example.com"]);
    s.inbox.take();
    // Only somebody who asked can know whether it arrived.
    let log = s.owner.get(&format!("{path}/deliveries")).await.ok();
    post("retry", log[0]["id"].clone()).await.refused(StatusCode::CONFLICT, "nothing to send");
    post("retry", log[1]["id"].clone()).await.ok();
    s.finished().await;
    assert_eq!(s.inbox.to(), ["busy@example.com"]);

    // Others can neither look nor send, and an admin can only look.
    let other = s.server.user("other", Role::Designer, false).await;
    for client in [&other, &s.admin] {
        let reply = client.post(&format!("{path}/retry"), json!(null)).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND);
    }
    s.admin.get(&format!("{path}/deliveries")).await.ok();
    assert_eq!(other.get(&format!("{path}/deliveries")).await.status, StatusCode::NOT_FOUND);
    let stop = other.post(&format!("{path}/stop"), json!(null)).await;
    assert_eq!(stop.status, StatusCode::NOT_FOUND);

    // Values from another list must not be sent again.
    let mut changed = copies();
    changed["copies"]["params"] = json!({"customer": "mail"});
    s.owner.put(&path, changed).await.ok();
    assert_eq!(s.log(&id).await, []);
}

#[tokio::test]
async fn it_gives_up_when_nothing_goes_through() {
    let s = setup("gives_up").await;
    let people: Vec<_> = (0..12).map(|i| json!([format!("p{i}@example.com"), "north"])).collect();
    s.people(json!(people)).await;
    let id = s.add(copies()).await;
    let due = s.due().await;
    s.inbox.away.store(true, Ordering::SeqCst);
    s.tick(due).await;
    let state = s.state().await;
    assert_eq!((&state["last_status"], &state["copies_missed"]), (&json!("failed"), &json!(12)));
    assert!(text(&state["last_error"]).contains("5 in a row failed"), "{state}");
    s.inbox.away.store(false, Ordering::SeqCst);
    s.owner.post(&format!("/schedules/{id}/retry"), json!(null)).await.ok();
    s.finished().await;
    assert_eq!(s.inbox.take().len(), 12);

    // Rights that end in the middle end it for the rest.
    let mut people = people;
    people.insert(1, json!(["slow@example.com", "north"]));
    s.people(json!(people)).await;
    s.owner.post(&format!("/schedules/{id}/send"), json!(null)).await.ok();
    s.until(async || s.inbox.to().len() == 1 && s.log(&id).await[1].1 == "sending").await;
    invite(&s.admin, &s.folder, "user", &s.owner.id, json!("view")).await.ok();
    s.inbox.go_on.notify_one();
    s.finished().await;
    assert_eq!(s.inbox.to(), ["p0@example.com", "slow@example.com"]);
    assert!(text(&s.state().await["last_error"]).contains("no longer change"));
}

const TENANT: &str = "6731de76-14a6-49ae-97bc-6eba6914391e";
const APP: &str = "11111111-2222-4333-8444-555555555555";

/// Gives out the tokens `t1`, `t2` and so on for the right secret, or is out of order.
#[derive(Default)]
struct Entra {
    given: Mutex<usize>,
    broken: AtomicBool,
}

async fn give_token(
    State(entra): State<Arc<Entra>>,
    Path(tenant): Path<String>,
    Form(form): Form<HashMap<String, String>>,
) -> (StatusCode, Json<Value>) {
    if entra.broken.load(Ordering::SeqCst) {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({})));
    }
    assert_eq!((tenant.as_str(), form["client_id"].as_str()), (TENANT, APP));
    assert_eq!(form["grant_type"], "client_credentials");
    assert_eq!(form["scope"], "https://outlook.office365.com/.default");
    if form["client_secret"] != "s3cret&more=~" {
        let why = "AADSTS7000215: Invalid client secret provided. Trace ID: 1";
        let no = json!({"error": "invalid_client", "error_codes": [7000215],
                        "error_description": why});
        return (StatusCode::UNAUTHORIZED, Json(no));
    }
    let mut given = entra.given.lock().unwrap();
    *given += 1;
    let token = json!({"token_type": "Bearer", "expires_in": 3599,
                       "access_token": format!("t{given}")});
    (StatusCode::OK, Json(token))
}

#[tokio::test]
async fn microsoft_365_gets_a_token_instead_of_a_password() {
    const WRONG: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;
    let entra = Arc::new(Entra::default());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let login = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new()
        .route("/{tenant}/oauth2/v2.0/token", post(give_token))
        .with_state(entra.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let pace = Duration::from_millis(150);
    let s = setup_with("microsoft", |config, port| {
        config.microsoft =
            Places { login, host: "127.0.0.1".into(), port, security: Security::None, pace };
    })
    .await;
    let sign_in =
        |token: &str| format!("user=reports@example.com\u{1}auth=Bearer {token}\u{1}\u{1}");
    let only = |token: &str| *s.inbox.right.lock().unwrap() = Some(sign_in(token));
    let asked = || *entra.given.lock().unwrap();

    let mut account = mail_server(1);
    account["host"] = "smtp.evil.org".into();
    account["user"] = "reports@example.com".into();
    account["microsoft"] = json!({"tenant": TENANT, "client_id": APP});
    let save = async |account: &Value, secret: Option<&str>| {
        set_up_mail(&s.admin, true, account.clone(), secret).await
    };
    save(&account, None).await.refused(WRONG, "enter the client secret");
    save(&account, Some("the id")).await.refused(WRONG, "copy its value from Microsoft");
    // Entra knows the app, but nobody gave it the mailbox.
    only("none");
    save(&account, Some("s3cret&more=~")).await.refused(WRONG, "does not let it use this mailbox");
    // Then somebody does. That is only in a new token.
    only("t2");
    save(&account, Some("s3cret&more=~")).await.ok();
    let shown = s.admin.get("/mail/settings").await;
    assert!(!String::from_utf8_lossy(&shown.bytes).contains("s3cret"));
    assert_eq!(shown.ok()["server"]["host"], "127.0.0.1", "the token never goes anywhere else");

    // One token is enough for many messages, and they keep their distance.
    let people = json!(["a@example.com", "b@example.com", "c@example.com"]);
    let id = s.add(form(people)).await;
    let mut due = s.due().await;
    let start = Instant::now();
    s.tick(due).await;
    assert_eq!((s.inbox.take().len(), asked()), (3, 2));
    assert!(start.elapsed() >= pace * 2, "{:?}", start.elapsed());

    // A token that Microsoft no longer takes is not used for the next report as well.
    only("t3");
    let mut next = async || {
        due += TimeDelta::days(1);
        s.tick(due).await;
        (s.inbox.take().len(), s.state().await)
    };
    s.owner.put(&format!("/schedules/{id}"), form(json!(["a@example.com"]))).await.ok();
    let (count, state) = next().await;
    assert_eq!((count, &state["last_status"]), (0, &json!("failed")));
    assert_eq!(next().await.0, 1);

    // The secret belongs to the app, and not to the mailbox.
    account["user"] = "other@example.com".into();
    *s.inbox.right.lock().unwrap() = None;
    save(&account, None).await.ok();
    assert!(s.inbox.sign_ins.lock().unwrap().last().unwrap().starts_with("user=other@example.com"));
    account["microsoft"]["client_id"] = TENANT.into();
    save(&account, None).await.refused(WRONG, "enter the client secret again");
    account["microsoft"] = json!(null);
    save(&account, None).await.refused(WRONG, "unprotected");
    account["microsoft"] = json!({"tenant": "common", "client_id": APP});
    save(&account, Some("x")).await.refused(WRONG, "the tenant ID looks like");

    // Microsoft may be away for a moment.
    entra.broken.store(true, Ordering::SeqCst);
    account["microsoft"] = json!({"tenant": TENANT, "client_id": APP});
    account["user"] = "reports@example.com".into();
    save(&account, None).await.refused(WRONG, "status 503");
}
