//! Scheduled reports, sent to a mail server that lives inside the test.

mod common;

use axum::http::StatusCode;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::{DateTime, TimeDelta, Utc};
use common::*;
use reporter_server::auth::Role;
use reporter_server::schedules::tick;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

#[derive(Default)]
struct Inbox {
    /// Who each message was for, and the message.
    mails: Mutex<Vec<(String, String)>>,
    delayed: Mutex<HashSet<String>>,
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

/// Refuses `bad@` for good, and `busy@` the first time.
async fn talk(stream: TcpStream, inbox: Arc<Inbox>) -> std::io::Result<()> {
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    write.write_all(b"220 test\r\n").await?;
    let mut to = String::new();
    while let Some(line) = lines.next_line().await? {
        let command = line.to_uppercase();
        let reply = if command.starts_with("EHLO") {
            "250-test\r\n250 8BITMIME"
        } else if command.starts_with("RCPT TO:") {
            to = line[9..].split('>').next().unwrap().to_owned();
            if to.starts_with("bad@") {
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
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let inbox = Arc::new(Inbox::default());
    let received = inbox.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(talk(stream, received.clone()));
        }
    });
    let server = Server::new(name).await;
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
           "from": "Reports <reports@example.com>", "domains": ["example.com"], "max_mb": 1})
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
        reply.refused(WRONG, "enter the password again");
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
