//! Single sign-on, with an identity provider that lives inside the test.

mod common;

use axum::extract::{Form, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use common::*;
use openidconnect::core::{CoreJwsSigningAlgorithm, CoreRsaPrivateSigningKey};
use openidconnect::{JsonWebKeyId, PrivateSigningKey};
use reporter_server::auth::Role;
use reporter_server::sso::Settings;
use rsa::pkcs1::EncodeRsaPrivateKey;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const SECRET: &str = "s3cret/with+signs";

fn key() -> &'static CoreRsaPrivateSigningKey {
    static KEY: OnceLock<CoreRsaPrivateSigningKey> = OnceLock::new();
    KEY.get_or_init(|| make_key("one"))
}

fn make_key(id: &str) -> CoreRsaPrivateSigningKey {
    let key = rsa::RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 2048).unwrap();
    let pem = key.to_pkcs1_pem(Default::default()).unwrap();
    CoreRsaPrivateSigningKey::from_pem(&pem, Some(JsonWebKeyId::new(id.into()))).unwrap()
}

fn sign(key: &CoreRsaPrivateSigningKey, head: &Value, claims: &Value) -> String {
    let part = |v: &Value| URL_SAFE_NO_PAD.encode(v.to_string());
    let text = format!("{}.{}", part(head), part(claims));
    let how = CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256;
    let signature = key.sign(&how, text.as_bytes()).unwrap();
    format!("{text}.{}", URL_SAFE_NO_PAD.encode(signature))
}

struct Grant {
    challenge: String,
    token: String,
}

struct Idp {
    url: String,
    grants: Mutex<HashMap<String, Grant>>,
    /// The public keys, as the provider shows them.
    keys: Mutex<Vec<Value>>,
    asked: Mutex<Vec<String>>,
    profile: Mutex<Value>,
}

impl Idp {
    async fn start() -> Arc<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let idp = Arc::new(Idp {
            url: format!("http://{}", listener.local_addr().unwrap()),
            grants: Mutex::default(),
            keys: Mutex::new(vec![json!(key().as_verification_key())]),
            asked: Mutex::default(),
            profile: Mutex::default(),
        });
        let router = Router::new()
            .route("/.well-known/openid-configuration", get(discovery))
            .route("/keys", get(keys))
            .route("/token", post(token))
            .route("/me", get(profile))
            .with_state(idp.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        idp
    }

    fn settings(&self) -> Settings {
        Settings {
            issuer: self.url.clone(),
            client_id: "niral".into(),
            client_secret: SECRET.into(),
            name: "Contoso".into(),
            google_domains: vec![],
            ca_file: None,
            timeout: Duration::from_secs(1),
        }
    }

    async fn server(&self, name: &str) -> Server {
        Server::with(name, |config| config.sso = Some(self.settings())).await
    }

    fn times_asked(&self, path: &str) -> usize {
        self.asked.lock().unwrap().iter().filter(|p| *p == path).count()
    }
}

async fn discovery(State(idp): State<Arc<Idp>>) -> Json<Value> {
    idp.asked.lock().unwrap().push("discovery".into());
    let url = &idp.url;
    Json(json!({
        "issuer": url, "authorization_endpoint": format!("{url}/login"),
        "token_endpoint": format!("{url}/token"), "jwks_uri": format!("{url}/keys"),
        "userinfo_endpoint": format!("{url}/me"), "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256"]
    }))
}

async fn keys(State(idp): State<Arc<Idp>>) -> Json<Value> {
    Json(json!({"keys": *idp.keys.lock().unwrap()}))
}

/// As strict as a real provider: the secret, the address, the proof, and each code only once.
async fn token(
    State(idp): State<Arc<Idp>>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> (StatusCode, Json<Value>) {
    idp.asked.lock().unwrap().push("token".into());
    let encoded: String = "niral:s3cret%2Fwith%2Bsigns".into();
    let login = format!("Basic {}", STANDARD.encode(encoded));
    let no = |why| (StatusCode::BAD_REQUEST, Json(json!({"error": why})));
    if headers[header::AUTHORIZATION] != *login {
        return no("invalid_client");
    }
    let Some(grant) = idp.grants.lock().unwrap().remove(&form["code"]) else {
        return no("invalid_grant");
    };
    let proof = URL_SAFE_NO_PAD.encode(Sha256::digest(&form["code_verifier"]));
    if proof != grant.challenge || form["redirect_uri"] != format!("{ORIGIN}/api/sso/callback") {
        return no("invalid_grant");
    }
    let answer = json!({"access_token": "a", "token_type": "Bearer", "id_token": grant.token});
    (StatusCode::OK, Json(answer))
}

async fn profile(State(idp): State<Arc<Idp>>, headers: HeaderMap) -> Json<Value> {
    assert_eq!(headers[header::AUTHORIZATION], "Bearer a");
    Json(idp.profile.lock().unwrap().clone())
}

/// A visit to the provider, with the cookie the browser got before it.
struct Visit {
    query: HashMap<String, String>,
    cookie: String,
}

fn cookies(reply: &Reply) -> Vec<String> {
    let all = reply.headers.get_all(header::SET_COOKIE).iter();
    all.map(|c| c.to_str().unwrap().to_owned()).collect()
}

fn location(reply: &Reply) -> &str {
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    reply.headers[header::LOCATION].to_str().unwrap()
}

impl Visit {
    fn new(idp: &Idp, url: &str, reply: &Reply) -> Self {
        let url: openidconnect::url::Url = url.parse().unwrap();
        assert!(url.as_str().starts_with(&format!("{}/login?", idp.url)));
        let [cookie] = &cookies(reply)[..] else { panic!("one cookie") };
        for rule in ["HttpOnly", "SameSite=Lax", "Path=/api/sso", "Max-Age=600"] {
            assert!(cookie.contains(rule), "{cookie}");
        }
        let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(query["code_challenge_method"], "S256");
        assert_eq!(query["scope"], "openid profile email");
        Visit { query, cookie: cookie.split(';').next().unwrap().into() }
    }

    async fn start(idp: &Idp, client: &Client, to: &str) -> Self {
        let reply = client.get(&format!("/sso/start?to={to}")).await;
        Self::new(idp, location(&reply), &reply)
    }

    fn claims(&self, idp: &Idp, subject: &str) -> Value {
        let now = chrono::Utc::now().timestamp();
        json!({"iss": idp.url, "aud": "niral", "sub": subject, "iat": now, "exp": now + 300,
               "nonce": self.query["nonce"], "preferred_username": subject,
               "name": subject.to_uppercase()})
    }

    /// The provider agrees, and gives out this token for a new code.
    fn agree(&self, idp: &Idp, token: String) -> String {
        let code = format!("code-{}", self.query["state"]);
        let grant = Grant { challenge: self.query["code_challenge"].clone(), token };
        idp.grants.lock().unwrap().insert(code.clone(), grant);
        format!("/sso/callback?code={code}&state={}", self.query["state"])
    }

    /// Back from the provider, in the browser of `client`.
    async fn back(&self, client: &mut Client, path: &str) -> String {
        let session = client.cookie.clone();
        let both = session.iter().chain([&self.cookie]).cloned().collect::<Vec<_>>().join("; ");
        client.cookie = Some(both);
        let reply = client.get(path).await;
        client.cookie = session;
        let set = cookies(&reply);
        assert!(set[0].starts_with("reporter_sso=;") && set[0].contains("Max-Age=0"), "{set:?}");
        if let Some(new) = set.get(1) {
            assert!(new.starts_with("reporter_session=") && new.contains("HttpOnly"), "{new}");
            client.cookie = Some(new.split(';').next().unwrap().into());
        }
        location(&reply).to_owned()
    }
}

fn head() -> Value {
    json!({"alg": "RS256", "typ": "JWT", "kid": "one"})
}

/// Signs in as `subject`, after a change to what the provider says.
async fn visit(
    idp: &Idp,
    client: &mut Client,
    subject: &str,
    change: impl FnOnce(&mut Value),
) -> String {
    let visit = Visit::start(idp, client, "/reports/1").await;
    let mut claims = visit.claims(idp, subject);
    change(&mut claims);
    let path = visit.agree(idp, sign(key(), &head(), &claims));
    visit.back(client, &path).await
}

#[tokio::test]
async fn signing_in() {
    let idp = Idp::start().await;
    let server = idp.server("sso_in").await;
    let admin = server.user("boss", Role::Admin, true).await;
    let secret = folder(&admin, "Secret", &[]).await;

    let mut maya = server.stranger();
    assert_eq!(maya.get("/sso").await.ok(), "Contoso");
    assert_eq!(visit(&idp, &mut maya, "maya", |_| {}).await, "/reports/1");
    let me = maya.get("/me").await.ok();
    assert_eq!((&me["username"], &me["display_name"]), (&json!("maya"), &json!("MAYA")));
    // A new person may see nothing until someone lets them.
    assert_eq!((&me["role"], &me["can_write_code"]), (&json!("viewer"), &json!(false)));
    assert_eq!((&me["has_password"], &me["linked"]), (&json!(false), &json!(true)));
    assert_eq!(maya.get("/folders").await.ok(), json!([]));
    maya.get(&format!("/folders/{secret}")).await.refused(StatusCode::NOT_FOUND, "");

    // It stays the same account, whatever the provider calls them later.
    let mut again = server.stranger();
    visit(&idp, &mut again, "maya", |c| c["preferred_username"] = json!("boss")).await;
    assert_eq!(again.get("/me").await.ok()["id"], me["id"]);
    // The addresses of the provider were asked for once.
    assert_eq!(idp.times_asked("discovery"), 1);

    // Without a password, no password works, and there is none to change.
    for password in ["", "null", PASSWORD] {
        let status = server.stranger().sign_in("maya", password).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let change = json!({"current": "", "new": PASSWORD});
    let reply = maya.put("/me/password", change).await;
    reply.refused(StatusCode::UNPROCESSABLE_ENTITY, "no password");

    // Turning someone off ends it at once, and the provider cannot bring them back.
    let mut update = json!({"display_name": "Maya", "role": "viewer", "can_write_code": false,
                            "disabled": true});
    let path = format!("/users/{}", text(&me["id"]));
    admin.put(&path, update.clone()).await.ok();
    maya.get("/me").await.refused(StatusCode::UNAUTHORIZED, "");
    assert_eq!(visit(&idp, &mut maya, "maya", |_| {}).await, "/?sso=turned_off");
    update["disabled"] = json!(false);
    admin.put(&path, update.clone()).await.ok();
    assert_eq!(visit(&idp, &mut maya, "maya", |_| {}).await, "/reports/1");

    // Someone must keep one way to sign in.
    update["unlink"] = json!(true);
    let reply = admin.put(&path, update.clone()).await;
    reply.refused(StatusCode::UNPROCESSABLE_ENTITY, "set a password too");
    update["password"] = json!(PASSWORD);
    admin.put(&path, update).await.ok();
    maya.get("/me").await.refused(StatusCode::UNAUTHORIZED, "");
    assert_eq!(maya.sign_in("maya", PASSWORD).await, StatusCode::NO_CONTENT);
    assert_eq!(maya.get("/me").await.ok()["linked"], false);
    assert_eq!(visit(&idp, &mut maya, "maya", |_| {}).await, "/?sso=name_taken");
}

#[tokio::test]
async fn names_never_open_an_account() {
    let idp = Idp::start().await;
    let server = idp.server("sso_names").await;
    let admin = server.user("Boss", Role::Admin, true).await;
    let mut other = server.stranger();
    for name in ["boss", " BOSS "] {
        let claim = |c: &mut Value| {
            c["preferred_username"] = json!(name);
            c["email"] = json!("boss@example.com");
            c["email_verified"] = json!(true);
        };
        assert_eq!(visit(&idp, &mut other, "x", claim).await, "/?sso=name_taken");
        other.get("/me").await.refused(StatusCode::UNAUTHORIZED, "");
    }
    assert_eq!(admin.get("/me").await.ok()["linked"], false);

    // Without a username the email address serves as one, and else the provider is asked.
    let drop_name = |c: &mut Value| {
        c.as_object_mut().unwrap().remove("preferred_username");
    };
    let email = |c: &mut Value| {
        drop_name(c);
        c["email"] = json!("ann@example.com");
    };
    assert_eq!(visit(&idp, &mut other, "ann", email).await, "/reports/1");
    assert_eq!(other.get("/me").await.ok()["username"], "ann@example.com");
    *idp.profile.lock().unwrap() = json!({"sub": "bea", "preferred_username": "bea.b"});
    assert_eq!(visit(&idp, &mut other, "bea", drop_name).await, "/reports/1");
    assert_eq!(other.get("/me").await.ok()["username"], "bea.b");
    // That answer is about someone else.
    assert_eq!(visit(&idp, &mut server.stranger(), "eve", drop_name).await, "/?sso=failed");
    let long = |c: &mut Value| c["preferred_username"] = json!("x".repeat(201));
    assert_eq!(visit(&idp, &mut server.stranger(), "long", long).await, "/?sso=failed");
}

#[tokio::test]
async fn forged_answers_are_refused() {
    let idp = Idp::start().await;
    let server = idp.server("sso_forged").await;
    let mut client = server.stranger();
    let now = chrono::Utc::now().timestamp();
    for (claim, value) in [
        ("iss", json!("https://evil.test")),
        ("aud", json!("another-app")),
        ("aud", json!(["niral", "another-app"])),
        ("exp", json!(now - 1)),
        ("nonce", json!("another")),
        ("nonce", Value::Null),
    ] {
        let end = visit(&idp, &mut client, "x", |c| c[claim] = value.clone()).await;
        assert_eq!(end, "/?sso=failed", "{claim}: {value}");
    }

    let stranger = make_key("one");
    let visit = Visit::start(&idp, &client, "/").await;
    let claims = visit.claims(&idp, "x");
    let good = sign(key(), &head(), &claims);
    let parts: Vec<_> = good.split('.').collect();
    let none = URL_SAFE_NO_PAD.encode(json!({"alg": "none"}).to_string());
    let mut other = claims.clone();
    other["sub"] = json!("y");
    let other = URL_SAFE_NO_PAD.encode(other.to_string());
    for (what, token) in [
        ("another key", sign(&stranger, &head(), &claims)),
        ("unsigned", format!("{none}.{}.", parts[1])),
        ("unsigned, with the signature", format!("{none}.{}.{}", parts[1], parts[2])),
        ("changed", format!("{}.{other}.{}", parts[0], parts[2])),
        ("another method", sign(key(), &json!({"alg": "HS256"}), &claims)),
        ("nonsense", "x".into()),
    ] {
        let path = visit.agree(&idp, token);
        assert_eq!(visit.back(&mut client, &path).await, "/?sso=failed", "{what}");
    }

    // The way back only works in the browser where it began, and with its state.
    let path = visit.agree(&idp, good.clone());
    let elsewhere = Visit::start(&idp, &client, "/").await;
    let asked = idp.times_asked("token");
    let no_cookie = client.get(&path).await;
    assert_eq!(location(&no_cookie), "/?sso=expired");
    assert_eq!(elsewhere.back(&mut client, &path).await, "/?sso=expired");
    let no_state = path.split("&state").next().unwrap();
    assert_eq!(visit.back(&mut client, no_state).await, "/?sso=expired");
    let state = &visit.query["state"];
    let no_code = format!("/sso/callback?state={state}");
    assert_eq!(visit.back(&mut client, &no_code).await, "/?sso=expired");
    let denied = format!("/sso/callback?state={state}&error=access_denied&error_description=evil");
    assert_eq!(visit.back(&mut client, &denied).await, "/?sso=denied");
    let mut changed = Visit { query: visit.query.clone(), cookie: visit.cookie.clone() };
    changed.cookie.replace_range(20..21, if &changed.cookie[20..21] == "A" { "B" } else { "A" });
    assert_eq!(changed.back(&mut client, &path).await, "/?sso=expired");
    assert_eq!(idp.times_asked("token"), asked, "none of these reached the provider");
    assert_eq!(client.cookie, None);

    // After all that, the real one still works, and only once.
    assert_eq!(visit.back(&mut client, &path).await, "/");
    assert_eq!(visit.back(&mut client, &path).await, "/?sso=failed");
    let people = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM users");
    assert_eq!(people.fetch_one(&server.app.db).await.unwrap(), 1);

    // Nobody can be sent on to another site.
    for to in ["//evil.test", "https://evil.test", "/%5Cevil.test", "/%09/evil.test"] {
        let visit = Visit::start(&idp, &client, to).await;
        let path = visit.agree(&idp, sign(key(), &head(), &visit.claims(&idp, "x")));
        assert_eq!(visit.back(&mut client, &path).await, "/", "{to}");
    }
}

#[tokio::test]
async fn connecting_an_account() {
    let idp = Idp::start().await;
    let server = idp.server("sso_link").await;
    let mut admin = server.user("boss", Role::Admin, true).await;
    let mut ben = server.user("ben", Role::Viewer, false).await;

    let link = json!({"password": PASSWORD});
    server.stranger().post("/sso/link", link.clone()).await.refused(StatusCode::UNAUTHORIZED, "");
    // An unlocked computer is not enough.
    let reply = admin.post("/sso/link", json!({"password": "wrong"})).await;
    reply.refused(StatusCode::UNPROCESSABLE_ENTITY, "wrong");

    let begin = async |client: &Client| {
        let reply = client.post("/sso/link", link.clone()).await;
        let url = text(&reply.json());
        Visit::new(&idp, &url, &reply)
    };
    let signed = |v: &Visit, who| v.agree(&idp, sign(key(), &head(), &v.claims(&idp, who)));

    // Someone else signed in here in the meantime, or nobody is any more.
    let visit = begin(&admin).await;
    let path = signed(&visit, "b-1");
    assert_eq!(visit.back(&mut ben, &path).await, "/?sso=expired");
    let path = signed(&visit, "b-1");
    assert_eq!(visit.back(&mut server.stranger(), &path).await, "/?sso=expired");

    let path = signed(&visit, "b-1");
    let before = admin.cookie.clone();
    assert_eq!(visit.back(&mut admin, &path).await, "/?sso=linked");
    assert_eq!(admin.cookie, before);
    admin.post("/sso/link", link.clone()).await.refused(StatusCode::CONFLICT, "already");
    // One identity opens one account.
    let visit = begin(&ben).await;
    let path = signed(&visit, "b-1");
    assert_eq!(visit.back(&mut ben, &path).await, "/?sso=in_use");

    // From now on both ways lead to the same account.
    let mut other = server.stranger();
    assert_eq!(self::visit(&idp, &mut other, "b-1", |_| {}).await, "/reports/1");
    assert_eq!(other.get("/me").await.ok()["id"], admin.id);
    assert_eq!(other.sign_in("boss", PASSWORD).await, StatusCode::NO_CONTENT);
}

/// Providers often send an email address as the name. Then the first visit makes a second
/// account, and an admin can put that right.
#[tokio::test]
async fn a_second_account_by_mistake() {
    let idp = Idp::start().await;
    let server = idp.server("sso_second").await;
    let admin = server.user("boss", Role::Admin, true).await;
    let mut maya = server.user("maya", Role::Designer, true).await;
    folder(&admin, "Sales", &[(&maya, "edit")]).await;

    let who = "maya@example.com";
    let mut mistake = server.stranger();
    assert_eq!(visit(&idp, &mut mistake, who, |_| {}).await, "/reports/1");
    let second = text(&mistake.get("/me").await.ok()["id"]);
    assert_ne!(second, maya.id);

    let connect = async |maya: &mut Client| {
        let reply = maya.post("/sso/link", json!({"password": PASSWORD})).await;
        let visit = Visit::new(&idp, &text(&reply.json()), &reply);
        let path = visit.agree(&idp, sign(key(), &head(), &visit.claims(&idp, who)));
        visit.back(maya, &path).await
    };
    assert_eq!(connect(&mut maya).await, "/?sso=in_use");
    let fix = json!({"display_name": "Maya (not used)", "role": "viewer", "can_write_code": false,
                     "disabled": true, "unlink": true, "password": "never used again"});
    admin.put(&format!("/users/{second}"), fix).await.ok();
    assert_eq!(connect(&mut maya).await, "/?sso=linked");

    let mut again = server.stranger();
    assert_eq!(visit(&idp, &mut again, who, |_| {}).await, "/reports/1");
    let me = again.get("/me").await.ok();
    assert_eq!((&me["id"], &me["role"]), (&json!(maya.id), &json!("designer")));
    assert_eq!(again.get("/folders").await.ok()[0]["name"], "Sales");
}

#[tokio::test]
async fn a_silent_provider_holds_nobody_up() {
    let idp = Idp::start().await;
    // Takes connections and never says a word.
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!("http://{}", silent.local_addr().unwrap());
    tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((stream, _)) = silent.accept().await {
            open.push(stream);
        }
    });
    let settings = Settings { issuer, ..idp.settings() };
    let server = Server::with("sso_silent", |c| c.sso = Some(settings)).await;
    let start = Instant::now();
    let all = (0..8).map(|_| {
        let client = server.stranger();
        tokio::spawn(async move { location(&client.get("/sso/start").await).to_owned() })
    });
    for one in all.collect::<Vec<_>>() {
        assert_eq!(one.await.unwrap(), "/?sso=unavailable");
    }
    // One wait of a second for all of them, and not one each.
    assert!(start.elapsed() < Duration::from_secs(3), "{:?}", start.elapsed());
}

#[tokio::test]
async fn only_the_right_google_accounts() {
    let idp = Idp::start().await;
    let settings = Settings { google_domains: vec!["example.com".into()], ..idp.settings() };
    let server = Server::with("sso_google", |c| c.sso = Some(settings)).await;
    let mut client = server.stranger();
    // An address at the domain proves nothing: a private account can have one.
    let email = |c: &mut Value| c["email"] = json!("x@example.com");
    assert_eq!(visit(&idp, &mut client, "x", email).await, "/?sso=wrong_domain");
    let other = |c: &mut Value| c["hd"] = json!("example.com.evil.test");
    assert_eq!(visit(&idp, &mut client, "x", other).await, "/?sso=wrong_domain");
    let right = |c: &mut Value| c["hd"] = json!("Example.com");
    assert_eq!(visit(&idp, &mut client, "x", right).await, "/reports/1");
}

#[tokio::test]
async fn sessions_end_however_active() {
    let idp = Idp::start().await;
    let server = idp.server("sso_end").await;
    let by_password = server.user("ben", Role::Viewer, false).await;
    let mut maya = server.stranger();
    visit(&idp, &mut maya, "maya", |_| {}).await;
    let left = async |name: &str| -> f64 {
        let sql = "SELECT extract(epoch FROM expires_at - now())::float8 FROM sessions
                   JOIN users ON users.id = user_id WHERE username = $1";
        sqlx::query_scalar(sql).bind(name).fetch_one(&server.app.db).await.unwrap()
    };
    // Eleven hours later.
    let sql = "UPDATE sessions SET expires_at = expires_at - interval '11 hours',
               ends_at = ends_at - interval '11 hours'";
    sqlx::query(sql).execute(&server.app.db).await.unwrap();
    maya.get("/me").await.ok();
    by_password.get("/me").await.ok();
    assert!(left("maya").await < 3601.0);
    assert!(left("ben").await > 11.0 * 3600.0);
    let sql = "UPDATE sessions SET expires_at = now(), ends_at = now() WHERE ends_at IS NOT NULL";
    sqlx::query(sql).execute(&server.app.db).await.unwrap();
    maya.get("/me").await.refused(StatusCode::UNAUTHORIZED, "");
}

#[tokio::test]
async fn at_the_same_moment() {
    let idp = Idp::start().await;
    let server = idp.server("sso_twice").await;
    let clients: Vec<_> = (0..6).map(|_| server.stranger()).collect();
    let all = clients.into_iter().map(|mut client| {
        let idp = idp.clone();
        tokio::spawn(async move { visit(&idp, &mut client, "maya", |_| {}).await })
    });
    for one in all.collect::<Vec<_>>() {
        assert_eq!(one.await.unwrap(), "/reports/1");
    }
    let people = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM users");
    assert_eq!(people.fetch_one(&server.app.db).await.unwrap(), 1);
}

#[tokio::test]
async fn providers_change_and_fail() {
    let idp = Idp::start().await;
    let server = idp.server("sso_down").await;
    let mut client = server.stranger();
    visit(&idp, &mut client, "maya", |_| {}).await;
    // A new key, which was not there when the server asked.
    let new = make_key("two");
    *idp.keys.lock().unwrap() = vec![json!(new.as_verification_key())];
    let visit = Visit::start(&idp, &client, "/").await;
    let head = json!({"alg": "RS256", "kid": "two"});
    let path = visit.agree(&idp, sign(&new, &head, &visit.claims(&idp, "maya")));
    assert_eq!(visit.back(&mut client, &path).await, "/");

    // Nobody answers. The server starts anyway, and passwords work.
    let settings = Settings { issuer: "http://127.0.0.1:1".into(), ..idp.settings() };
    let server = Server::with("sso_nobody", |c| c.sso = Some(settings)).await;
    let ben = server.user("ben", Role::Viewer, false).await;
    assert_eq!(location(&ben.get("/sso/start").await), "/?sso=unavailable");
    let reply = ben.post("/sso/link", json!({"password": PASSWORD})).await;
    reply.refused(StatusCode::UNPROCESSABLE_ENTITY, "try again later");
    // It says it is someone else.
    let settings = Settings { issuer: format!("{}/", idp.url), ..idp.settings() };
    let server = Server::with("sso_other", |c| c.sso = Some(settings)).await;
    assert_eq!(location(&server.stranger().get("/sso/start").await), "/?sso=unavailable");

    // Without a provider there is nothing to find.
    let server = Server::new("sso_none").await;
    let ben = server.user("ben", Role::Viewer, false).await;
    assert_eq!(ben.get("/sso").await.ok(), Value::Null);
    for path in ["/sso/start", "/sso/callback?code=x&state=y"] {
        ben.get(path).await.refused(StatusCode::NOT_FOUND, "");
    }
}
