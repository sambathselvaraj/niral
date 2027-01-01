//! A server with a database of its own, and people who use it.
#![allow(dead_code)]

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use reporter_server::auth::{NewUser, Role, insert_user};
use reporter_server::config::Config;
use reporter_server::{App, router};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, Connection, PgConnection};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

pub const ORIGIN: &str = "http://reports.test";
pub const PASSWORD: &str = "correct horse battery";

pub fn db_port() -> String {
    std::env::var("REPORTER_TEST_DB_PORT").unwrap_or_else(|_| "5460".into())
}

pub fn db_password() -> String {
    std::env::var("REPORTER_DB_PASSWORD").unwrap_or_else(|_| "reporter-dev".into())
}

pub struct Server {
    pub app: Arc<App>,
    pub router: Router,
    pub dir: PathBuf,
}

impl Server {
    pub async fn new(name: &str) -> Self {
        Self::with(name, |_| {}).await
    }

    pub async fn with(name: &str, change: impl FnOnce(&mut Config)) -> Self {
        let base = format!("postgres://reporter:{}@127.0.0.1:{}", db_password(), db_port());
        let mut admin = PgConnection::connect(&format!("{base}/reporter")).await.unwrap();
        let database = format!("reporter_test_{name}");
        for sql in [
            format!("DROP DATABASE IF EXISTS {database} WITH (FORCE)"),
            format!("CREATE DATABASE {database}"),
        ] {
            sqlx::raw_sql(AssertSqlSafe(sql)).execute(&mut admin).await.unwrap();
        }
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("server_{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("allowed")).unwrap();
        let mut config = Config {
            database_url: format!("{base}/{database}"),
            secret_key: [7; 32],
            data_dir: dir.join("data"),
            listen: "127.0.0.1:0".parse().unwrap(),
            public_url: ORIGIN.into(),
            sqlite_dirs: vec![dir.join("allowed")],
            web_dir: None,
            fonts_dir: None,
            workers: 2,
            run_timeout: Duration::from_secs(20),
            keep_output: Duration::from_secs(3600),
            max_rows: 100_000,
            mail_ca_file: None,
            mail_retry_after: Duration::from_millis(50),
            microsoft: Default::default(),
            sso: None,
            sso_test_issuer: None,
            ai_test_url: None,
            claude_code: None,
        };
        change(&mut config);
        let app = App::new(config).await.unwrap();
        Server { router: router(app.clone()), app, dir }
    }

    pub async fn user(&self, name: &str, role: Role, can_write_code: bool) -> Client {
        let new = NewUser {
            username: name.into(),
            display_name: name.to_uppercase(),
            password: PASSWORD.into(),
            role,
            can_write_code,
        };
        let id = insert_user(&self.app, new).await.unwrap().to_string();
        let mut client = Client { router: self.router.clone(), cookie: None, id };
        assert_eq!(client.sign_in(name, PASSWORD).await, StatusCode::NO_CONTENT);
        client
    }

    pub fn stranger(&self) -> Client {
        Client { router: self.router.clone(), cookie: None, id: String::new() }
    }
}

pub struct Client {
    pub router: Router,
    pub cookie: Option<String>,
    pub id: String,
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: axum::http::HeaderMap,
    pub bytes: Vec<u8>,
}

impl Reply {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.bytes)
            .unwrap_or_else(|_| panic!("{}: {}", self.status, String::from_utf8_lossy(&self.bytes)))
    }

    #[track_caller]
    pub fn ok(self) -> Value {
        let text = String::from_utf8_lossy(&self.bytes);
        assert!(self.status.is_success(), "{}: {text}", self.status);
        if self.bytes.is_empty() { Value::Null } else { self.json() }
    }

    #[track_caller]
    pub fn refused(self, status: StatusCode, message: &str) {
        let text = String::from_utf8_lossy(&self.bytes);
        assert_eq!(self.status, status, "{text}");
        let error = self.json()["error"].to_string().replace('\\', "");
        assert!(error.contains(message), "{text}");
    }
}

impl Client {
    pub async fn send(&self, method: Method, path: &str, kind: &str, body: Vec<u8>) -> Reply {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("/api{path}"))
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, kind);
        if let Some(cookie) = &self.cookie {
            request = request.header(header::COOKIE, cookie);
        }
        let reply = self.router.clone().oneshot(request.body(Body::from(body)).unwrap()).await;
        let reply = reply.unwrap();
        Reply {
            status: reply.status(),
            headers: reply.headers().clone(),
            bytes: reply.into_body().collect().await.unwrap().to_bytes().to_vec(),
        }
    }

    pub async fn call(&self, method: &str, path: &str, body: Value) -> Reply {
        let method = method.parse().unwrap();
        self.send(method, path, "application/json", serde_json::to_vec(&body).unwrap()).await
    }

    pub async fn get(&self, path: &str) -> Reply {
        self.call("GET", path, Value::Null).await
    }

    pub async fn post(&self, path: &str, body: Value) -> Reply {
        self.call("POST", path, body).await
    }

    pub async fn put(&self, path: &str, body: Value) -> Reply {
        self.call("PUT", path, body).await
    }

    pub async fn import(&self, name: &str, content: &[u8]) -> Reply {
        self.import_all(&[(name, content)]).await
    }

    pub async fn import_all(&self, files: &[(&str, &[u8])]) -> Reply {
        let mut body = Vec::new();
        for (name, content) in files {
            let head = format!(
                "--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\r\n"
            );
            body.extend_from_slice(head.as_bytes());
            body.extend_from_slice(content);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(b"--XX--\r\n");
        self.send(Method::POST, "/draft/import", "multipart/form-data; boundary=XX", body).await
    }

    pub async fn upload(&self, folder: &str, name: &str, content: &[u8]) -> Reply {
        let mut body = format!(
            "--XX\r\nContent-Disposition: form-data; name=\"folder_id\"\r\n\r\n{folder}\r\n\
             --XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(content);
        body.extend_from_slice(b"\r\n--XX--\r\n");
        self.send(Method::POST, "/files", "multipart/form-data; boundary=XX", body).await
    }

    pub async fn sign_in(&mut self, username: &str, password: &str) -> StatusCode {
        let reply =
            self.post("/session", json!({"username": username, "password": password})).await;
        self.cookie = reply
            .headers
            .get(header::SET_COOKIE)
            .map(|c| c.to_str().unwrap().split(';').next().unwrap().to_owned());
        reply.status
    }

    /// Waits for a run to end and returns its final state.
    pub async fn wait(&self, run: Value) -> Value {
        let path = format!("/runs/{}", run.as_str().unwrap());
        for _ in 0..400 {
            let state = self.get(&path).await.ok();
            if !matches!(state["status"].as_str(), Some("queued" | "running")) {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the run never ended");
    }
}

pub fn text(value: &Value) -> String {
    value.as_str().unwrap().to_owned()
}

/// A report with one text box and the given datasets.
pub fn report(name: &str, datasets: Value) -> Value {
    json!({
        "schema_version": 1, "name": name, "datasets": datasets,
        "body": {"height": 20000, "items": [
            {"name": "title", "type": "text", "text": "Hello", "width": 80000, "height": 8000}
        ]}
    })
}

pub fn postgres_settings() -> Value {
    json!({"type": "postgres", "host": "127.0.0.1", "port": db_port().parse::<u16>().unwrap(),
           "database": "reporter", "user": "reporter"})
}

pub async fn connection(admin: &Client, users: &[&Client]) -> String {
    let form = json!({"name": "main", "settings": postgres_settings(), "password": db_password()});
    let id = text(&admin.post("/connections", form).await.ok());
    let ids: Vec<_> = users.iter().map(|u| &u.id).collect();
    let grants = json!({"users": ids, "groups": []});
    admin.put(&format!("/connections/{id}/grants"), grants).await.ok();
    id
}

/// A top-level folder and who may do what in it.
pub async fn folder(admin: &Client, name: &str, grants: &[(&Client, &str)]) -> String {
    let id = text(&admin.post("/folders", json!({"parent_id": null, "name": name})).await.ok());
    for (user, access) in grants {
        invite(admin, &id, "user", &user.id, json!(access)).await.ok();
    }
    id
}

/// `kind` is `user` or `group`, and `access` may be null.
pub async fn invite(by: &Client, folder: &str, kind: &str, id: &str, access: Value) -> Reply {
    let changes = json!([{"kind": kind, "id": id, "access": access}]);
    by.post(&format!("/folders/{folder}/grants"), changes).await
}

pub async fn group(admin: &Client, name: &str, members: &[&Client]) -> String {
    let ids: Vec<_> = members.iter().map(|m| &m.id).collect();
    text(&admin.post("/groups", json!({"name": name, "members": ids})).await.ok())
}
