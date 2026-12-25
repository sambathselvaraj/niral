//! Drives the real router against PostgreSQL from `docker compose up -d`. Each test gets a
//! database of its own.

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use reporter_server::auth::{NewUser, Role, insert_user};
use reporter_server::config::Config;
use reporter_server::{App, router, runs};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, Connection, PgConnection};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

const ORIGIN: &str = "http://reports.test";
const PASSWORD: &str = "correct horse battery";

fn db_port() -> String {
    std::env::var("REPORTER_TEST_DB_PORT").unwrap_or_else(|_| "5460".into())
}

fn db_password() -> String {
    std::env::var("REPORTER_DB_PASSWORD").unwrap_or_else(|_| "reporter-dev".into())
}

struct Server {
    app: Arc<App>,
    router: Router,
    dir: PathBuf,
}

impl Server {
    async fn new(name: &str) -> Self {
        Self::with(name, |_| {}).await
    }

    async fn with(name: &str, change: impl FnOnce(&mut Config)) -> Self {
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
        };
        change(&mut config);
        let app = App::new(config).await.unwrap();
        Server { router: router(app.clone()), app, dir }
    }

    async fn user(&self, name: &str, role: Role, can_write_code: bool) -> Client {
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

    fn stranger(&self) -> Client {
        Client { router: self.router.clone(), cookie: None, id: String::new() }
    }
}

struct Client {
    router: Router,
    cookie: Option<String>,
    id: String,
}

struct Reply {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    bytes: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.bytes)
            .unwrap_or_else(|_| panic!("{}: {}", self.status, String::from_utf8_lossy(&self.bytes)))
    }

    #[track_caller]
    fn ok(self) -> Value {
        let text = String::from_utf8_lossy(&self.bytes);
        assert!(self.status.is_success(), "{}: {text}", self.status);
        if self.bytes.is_empty() { Value::Null } else { self.json() }
    }

    #[track_caller]
    fn refused(self, status: StatusCode, message: &str) {
        let text = String::from_utf8_lossy(&self.bytes);
        assert_eq!(self.status, status, "{text}");
        let error = self.json()["error"].to_string().replace('\\', "");
        assert!(error.contains(message), "{text}");
    }
}

impl Client {
    async fn send(&self, method: Method, path: &str, kind: &str, body: Vec<u8>) -> Reply {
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

    async fn call(&self, method: &str, path: &str, body: Value) -> Reply {
        let method = method.parse().unwrap();
        self.send(method, path, "application/json", serde_json::to_vec(&body).unwrap()).await
    }

    async fn get(&self, path: &str) -> Reply {
        self.call("GET", path, Value::Null).await
    }

    async fn post(&self, path: &str, body: Value) -> Reply {
        self.call("POST", path, body).await
    }

    async fn put(&self, path: &str, body: Value) -> Reply {
        self.call("PUT", path, body).await
    }

    async fn upload(&self, folder: &str, name: &str, content: &[u8]) -> Reply {
        let mut body = format!(
            "--XX\r\nContent-Disposition: form-data; name=\"folder_id\"\r\n\r\n{folder}\r\n\
             --XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(content);
        body.extend_from_slice(b"\r\n--XX--\r\n");
        self.send(Method::POST, "/files", "multipart/form-data; boundary=XX", body).await
    }

    async fn sign_in(&mut self, username: &str, password: &str) -> StatusCode {
        let reply =
            self.post("/session", json!({"username": username, "password": password})).await;
        self.cookie = reply
            .headers
            .get(header::SET_COOKIE)
            .map(|c| c.to_str().unwrap().split(';').next().unwrap().to_owned());
        reply.status
    }

    /// Waits for a run to end and returns its final state.
    async fn wait(&self, run: Value) -> Value {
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

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_owned()
}

/// A report with one text box and the given datasets.
fn report(name: &str, datasets: Value) -> Value {
    json!({
        "schema_version": 1, "name": name, "datasets": datasets,
        "body": {"height": 20000, "items": [
            {"name": "title", "type": "text", "text": "Hello", "width": 80000, "height": 8000}
        ]}
    })
}

fn postgres_settings() -> Value {
    json!({"type": "postgres", "host": "127.0.0.1", "port": db_port().parse::<u16>().unwrap(),
           "database": "reporter", "user": "reporter"})
}

async fn connection(admin: &Client, users: &[&Client]) -> String {
    let form = json!({"name": "main", "settings": postgres_settings(), "password": db_password()});
    let id = text(&admin.post("/connections", form).await.ok());
    let ids: Vec<_> = users.iter().map(|u| &u.id).collect();
    admin.put(&format!("/connections/{id}/grants"), json!(ids)).await.ok();
    id
}

/// A top-level folder and who may do what in it.
async fn folder(admin: &Client, name: &str, grants: &[(&Client, &str)]) -> String {
    let id = text(&admin.post("/folders", json!({"parent_id": null, "name": name})).await.ok());
    let grants: Vec<_> =
        grants.iter().map(|(u, access)| json!({"user_id": u.id, "access": access})).collect();
    admin.put(&format!("/folders/{id}/grants"), json!(grants)).await.ok();
    id
}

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
    // The viewer is granted `edit` by mistake, which must not matter.
    let folder =
        folder(&admin, "Sales", &[(&coder, "edit"), (&designer, "edit"), (&viewer, "edit")]).await;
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
    let cases: Vec<(&str, String, Value, [u16; 6])> = vec![
        ("GET", "/me".into(), json!(null), [401, 0, 0, 0, 0, 0]),
        ("GET", "/fonts".into(), json!(null), [401, 0, 0, 0, 0, 0]),
        ("GET", "/users".into(), json!(null), [401, 403, 403, 403, 403, 0]),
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
        ("GET", format!("/folders/{folder}/grants"), json!(null), [401, 403, 403, 403, 403, 0]),
        ("PUT", format!("/folders/{none}/grants"), json!([]), [401, 403, 403, 403, 403, 0]),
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
        ("PUT", format!("/connections/{none}/grants"), json!([]), [401, 403, 403, 403, 403, 0]),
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
            [401, 403, 404, 0, 0, 0],
        ),
        ("DELETE", format!("/reports/{none}"), json!(null), [401, 404, 404, 404, 404, 404]),
        ("GET", format!("/reports/{id}/prompts"), json!(null), [401, 0, 404, 0, 0, 0]),
        ("GET", format!("/reports/{draft}/prompts"), json!(null), [401, 404, 404, 404, 404, 404]),
        ("POST", format!("/reports/{id}/runs"), json!({}), [401, 0, 404, 0, 0, 0]),
        ("POST", format!("/reports/{draft}/runs"), json!({}), [401, 404, 404, 404, 404, 404]),
        ("POST", "/draft/check".into(), plain.clone(), [401, 0, 0, 0, 0, 0]),
        ("POST", "/draft/prompts".into(), json!({"definition": plain}), [401, 403, 0, 0, 0, 0]),
        ("POST", "/draft/prompts".into(), json!({"definition": coded}), [401, 403, 403, 403, 0, 0]),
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
        ("GET", "/runs".into(), json!(null), [401, 0, 0, 0, 0, 0]),
        ("GET", format!("/runs/{none}"), json!(null), [401, 404, 404, 404, 404, 404]),
        ("POST", format!("/runs/{none}/cancel"), json!(null), [401, 404, 404, 404, 404, 404]),
        ("GET", format!("/runs/{none}/file"), json!(null), [401, 404, 404, 404, 404, 404]),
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
        for path in ["/draft/runs", "/draft/prompts", "/draft/data"] {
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

#[tokio::test]
async fn exporting_tables() {
    let server = Server::new("exporting").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let coder = server.user("coder", Role::Designer, true).await;
    let viewer = server.user("viewer", Role::Viewer, false).await;
    let shared = folder(&admin, "Shared", &[(&coder, "edit"), (&viewer, "view")]).await;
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
    reporter_server::runs::clean_up(&server.app).await.unwrap();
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
