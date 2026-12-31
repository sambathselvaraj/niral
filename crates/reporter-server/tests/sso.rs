//! Single sign-on, with an identity provider that lives inside the test.

mod common;

use axum::body::Body;
use axum::extract::{Form, State};
use axum::http::{HeaderMap, Request, StatusCode, header};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use common::*;
use openidconnect::core::{CoreJwsSigningAlgorithm, CoreRsaPrivateSigningKey};
use openidconnect::{JsonWebKeyId, PrivateSigningKey};
use reporter_server::auth::Role;
use reporter_server::sso::{Allow, Settings};
use rsa::pkcs1::EncodeRsaPrivateKey;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tower::ServiceExt;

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
            allow: Allow::Everyone,
            ca_file: None,
            timeout: Duration::from_secs(1),
        }
    }

    async fn server(&self, name: &str) -> Server {
        Server::with(name, |config| config.sso = Some(self.settings())).await
    }

    /// A server whose admins set the providers up in the app.
    async fn open_server(&self, name: &str) -> Server {
        Server::with(name, |config| config.sso_test_issuer = Some(self.url.clone())).await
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
    let known = match headers.get(header::AUTHORIZATION) {
        Some(sent) => *sent == *login,
        // The way Zoho describes.
        None => form["client_id"] == "niral" && form["client_secret"] == SECRET,
    };
    if !known {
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
        Self::start_at(idp, client, "fixed", to).await
    }

    async fn start_at(idp: &Idp, client: &Client, provider: &str, to: &str) -> Self {
        let reply = client.get(&format!("/sso/start?provider={provider}&to={to}")).await;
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
    visit_at(idp, client, "fixed", subject, change).await
}

async fn visit_at(
    idp: &Idp,
    client: &mut Client,
    provider: &str,
    subject: &str,
    change: impl FnOnce(&mut Value),
) -> String {
    let visit = Visit::start_at(idp, client, provider, "/reports/1").await;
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
    let contoso = json!([{"provider": "fixed", "name": "Contoso"}]);
    assert_eq!(maya.get("/sso").await.ok(), contoso);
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

    let link = json!({"provider": "fixed", "password": PASSWORD});
    server.stranger().post("/sso/link", link.clone()).await.refused(StatusCode::UNAUTHORIZED, "");
    // An unlocked computer is not enough.
    let reply = admin.post("/sso/link", json!({"provider": "fixed", "password": "wrong"})).await;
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
        let reply =
            maya.post("/sso/link", json!({"provider": "fixed", "password": PASSWORD})).await;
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
        tokio::spawn(
            async move { location(&client.get("/sso/start?provider=fixed").await).to_owned() },
        )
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
    let settings =
        Settings { allow: Allow::GoogleDomains(vec!["example.com".into()]), ..idp.settings() };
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

/// Somebody who is blocked at the provider must not go on with an AI tool or a key.
#[tokio::test]
async fn ai_access_needs_a_recent_sign_in() {
    let idp = Idp::start().await;
    let server = idp.server("sso_ai").await;
    let admin = server.user("admin", Role::Admin, false).await;
    let mut maya = server.stranger();
    visit(&idp, &mut maya, "maya", |_| {}).await;
    let sql = "UPDATE users SET role = 'designer' WHERE password_hash IS NULL";
    sqlx::query(sql).execute(&server.app.db).await.unwrap();
    let sql = "UPDATE ai_settings SET mcp_enabled = true";
    sqlx::query(sql).execute(&server.app.db).await.unwrap();
    let make = async |client: &Client| {
        let form = json!({"name": "k", "days": 365});
        text(&client.post("/ai/keys", form).await.ok())
    };
    let (key, of_admin) = (make(&maya).await, make(&admin).await);
    let ping = async |key: &str| {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string();
        let request = Request::post("/mcp")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {key}"));
        let reply = server.router.clone().oneshot(request.body(Body::from(body)).unwrap());
        reply.await.unwrap().status()
    };
    // The same for a key that only runs reports. There is no such report.
    let form = json!({"name": "k", "days": 365});
    let runs = text(&maya.post("/keys", form).await.ok());
    let run = async || {
        let path = "/api/v1/reports/00000000-0000-0000-0000-000000000000/parameters";
        let request = Request::get(path).header(header::AUTHORIZATION, format!("Bearer {runs}"));
        let reply = server.router.clone().oneshot(request.body(Body::empty()).unwrap());
        reply.await.unwrap().status()
    };
    assert_eq!((ping(&key).await, run().await), (StatusCode::OK, StatusCode::NOT_FOUND));
    let sql = "UPDATE users SET confirmed_at = confirmed_at - interval '12 hours'";
    sqlx::query(sql).execute(&server.app.db).await.unwrap();
    assert_eq!((ping(&key).await, run().await), (StatusCode::FORBIDDEN, StatusCode::FORBIDDEN));
    // Nobody else can end the access of someone with a password.
    assert_eq!(ping(&of_admin).await, StatusCode::OK);
    visit(&idp, &mut maya, "maya", |_| {}).await;
    assert_eq!((ping(&key).await, run().await), (StatusCode::OK, StatusCode::NOT_FOUND));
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
    assert_eq!(location(&ben.get("/sso/start?provider=fixed").await), "/?sso=unavailable");
    let reply = ben.post("/sso/link", json!({"provider": "fixed", "password": PASSWORD})).await;
    reply.refused(StatusCode::UNPROCESSABLE_ENTITY, "try again later");
    // It says it is someone else.
    let settings = Settings { issuer: format!("{}/", idp.url), ..idp.settings() };
    let server = Server::with("sso_other", |c| c.sso = Some(settings)).await;
    assert_eq!(
        location(&server.stranger().get("/sso/start?provider=fixed").await),
        "/?sso=unavailable"
    );

    // Without a provider there is nothing to find.
    let server = Server::new("sso_none").await;
    let ben = server.user("ben", Role::Viewer, false).await;
    assert_eq!(ben.get("/sso").await.ok(), json!([]));
    for provider in ["fixed", "google", "microsoft", "zoho"] {
        let reply = ben.get(&format!("/sso/start?provider={provider}")).await;
        assert_eq!(location(&reply), "/?sso=unavailable");
    }
    let reply = ben.get("/sso/callback?code=x&state=y").await;
    assert_eq!(location(&reply), "/?sso=expired");
}

const TENANT: &str = "72f988bf-86f1-41af-91ab-2d7cd011db47";

fn organization(provider: &str) -> Value {
    match provider {
        "google" => json!({"provider": "google", "domains": ["example.com"]}),
        "microsoft" => json!({"provider": "microsoft", "tenant": TENANT}),
        _ => json!({"provider": "zoho", "region": "in", "domains": ["example.com"]}),
    }
}

fn setup(provider: &str) -> Value {
    json!({"enabled": true, "client_id": "niral", "client_secret": SECRET,
           "organization": organization(provider)})
}

async fn choices(client: &Client) -> Vec<String> {
    let all = client.get("/sso").await.ok();
    all.as_array().unwrap().iter().map(|c| text(&c["provider"])).collect()
}

#[tokio::test]
async fn admins_set_up_providers() {
    let idp = Idp::start().await;
    let server = idp.open_server("sso_setup").await;
    let admin = server.user("boss", Role::Admin, true).await;
    let designer = server.user("dora", Role::Designer, true).await;
    let viewer = server.user("vik", Role::Viewer, false).await;
    let stranger = server.stranger();

    // Nobody else can look, change or remove, and that they tried leaves nothing behind.
    for (client, status) in [
        (&designer, StatusCode::FORBIDDEN),
        (&viewer, StatusCode::FORBIDDEN),
        (&stranger, StatusCode::UNAUTHORIZED),
    ] {
        client.get("/sso/settings").await.refused(status, "");
        client.put("/sso/settings", setup("google")).await.refused(status, "");
        client.call("DELETE", "/sso/settings/google", Value::Null).await.refused(status, "");
    }
    let all = admin.get("/sso/settings").await.ok();
    assert_eq!(all["providers"], json!([]));
    assert_eq!(all["callback"], format!("{ORIGIN}/api/sso/callback"));

    // The sign-in page offers what is turned on, and only that.
    assert_eq!(choices(&stranger).await, [""; 0]);
    for provider in ["zoho", "google", "microsoft"] {
        admin.put("/sso/settings", setup(provider)).await.ok();
    }
    assert_eq!(choices(&stranger).await, ["google", "microsoft", "zoho"]);
    let mut off = setup("microsoft");
    off["enabled"] = json!(false);
    off.as_object_mut().unwrap().remove("client_secret");
    admin.put("/sso/settings", off).await.ok();
    assert_eq!(choices(&stranger).await, ["google", "zoho"]);
    let reply = stranger.get("/sso/start?provider=microsoft").await;
    assert_eq!(location(&reply), "/?sso=unavailable");
    // What strangers see says nothing about the settings.
    let public = stranger.get("/sso").await.ok();
    assert_eq!(public[0], json!({"provider": "google", "name": "Google"}));

    // Admins do not get the secret back either, and the database only has it encrypted.
    let reply = admin.get("/sso/settings").await;
    let shown = String::from_utf8(reply.bytes.clone()).unwrap();
    assert!(shown.contains("niral") && !shown.contains(SECRET), "{shown}");
    assert_eq!(reply.ok()["providers"][1]["enabled"], false);
    let rows: Vec<(Vec<u8>, String)> =
        sqlx::query_as("SELECT secret, sso_providers::text FROM sso_providers")
            .fetch_all(&server.app.db)
            .await
            .unwrap();
    assert_eq!(rows.len(), 3);
    for (sealed, row) in &rows {
        assert!(!sealed.windows(SECRET.len()).any(|w| w == SECRET.as_bytes()));
        assert!(!row.contains(SECRET), "{row}");
    }

    let delete = admin.call("DELETE", "/sso/settings/google", Value::Null).await;
    delete.ok();
    assert_eq!(choices(&stranger).await, ["zoho"]);
    let again = admin.call("DELETE", "/sso/settings/google", Value::Null).await;
    again.refused(StatusCode::NOT_FOUND, "");
}

#[tokio::test]
async fn unsafe_settings_are_refused() {
    let idp = Idp::start().await;
    let server = idp.open_server("sso_unsafe").await;
    let admin = server.user("boss", Role::Admin, true).await;
    let refused = async |provider: &str, change: &dyn Fn(&mut Value), why: &str| {
        let mut form = setup(provider);
        change(&mut form);
        let reply = admin.put("/sso/settings", form).await;
        reply.refused(StatusCode::UNPROCESSABLE_ENTITY, why);
    };
    // Without a limit, everyone in the world could have an account here.
    refused("google", &|f| f["organization"]["domains"] = json!([]), "anyone").await;
    refused("zoho", &|f| f["organization"]["domains"] = json!([" "]), "anyone").await;
    for tenant in ["", "common", "organizations", "consumers", "contoso.com"] {
        refused("microsoft", &|f| f["organization"]["tenant"] = json!(tenant), "tenant ID").await;
    }
    let private = "9188040d-6c67-4c5b-b112-36a304b66dad";
    refused("microsoft", &|f| f["organization"]["tenant"] = json!(private), "private").await;
    refused("google", &|f| f["client_secret"] = json!(" "), "client secret").await;
    refused("google", &|f| f["client_id"] = json!(""), "client ID").await;
    assert_eq!(admin.get("/sso/settings").await.ok()["providers"], json!([]));

    // A stored secret stays with the settings it was entered for.
    admin.put("/sso/settings", setup("google")).await.ok();
    let no_secret = |f: &mut Value| {
        f.as_object_mut().unwrap().remove("client_secret");
        f["client_id"] = json!("another");
    };
    refused("google", &no_secret, "again").await;

    // A secret that was moved to another provider, or whose key is gone, opens nothing.
    admin.put("/sso/settings", setup("zoho")).await.ok();
    let sql = "UPDATE sso_providers SET revision = gen_random_uuid(),
        secret = (SELECT secret FROM sso_providers WHERE provider = 'google')
        WHERE provider = 'zoho'";
    sqlx::query(sql).execute(&server.app.db).await.unwrap();
    let all = admin.get("/sso/settings").await.ok();
    assert_eq!(all["providers"][0]["secret_lost"], false);
    assert_eq!(all["providers"][1]["secret_lost"], true);
    let reply = admin.get("/sso/start?provider=zoho").await;
    assert_eq!(location(&reply), "/?sso=unavailable");
    // The others go on working.
    Visit::start_at(&idp, &admin, "google", "/").await;
}

#[tokio::test]
async fn settings_apply_at_once() {
    let idp = Idp::start().await;
    let server = idp.open_server("sso_at_once").await;
    let admin = server.user("boss", Role::Admin, true).await;
    let mut maya = server.stranger();
    let hd = |domain: &'static str| move |c: &mut Value| c["hd"] = json!(domain);

    let mut form = setup("google");
    form["client_secret"] = json!("wrong");
    admin.put("/sso/settings", form).await.ok();
    let end = visit_at(&idp, &mut maya, "google", "maya", hd("example.com")).await;
    assert_eq!(end, "/?sso=failed");
    admin.put("/sso/settings", setup("google")).await.ok();
    let end = visit_at(&idp, &mut maya, "google", "maya", hd("example.com")).await;
    assert_eq!(end, "/reports/1");
    let end = visit_at(&idp, &mut maya, "google", "x", |_| {}).await;
    assert_eq!(end, "/?sso=wrong_domain");

    // Another domain, with the secret that is already there.
    let mut form = setup("google");
    form.as_object_mut().unwrap().remove("client_secret");
    form["organization"]["domains"] = json!(["@Other.test"]);
    admin.put("/sso/settings", form).await.ok();
    let end = visit_at(&idp, &mut maya, "google", "maya", hd("example.com")).await;
    assert_eq!(end, "/?sso=wrong_domain");
    let end = visit_at(&idp, &mut maya, "google", "maya", hd("other.test")).await;
    assert_eq!(end, "/reports/1");

    // Turned off while someone is at the provider. The other provider does not step in.
    admin.put("/sso/settings", setup("microsoft")).await.ok();
    let visit = Visit::start_at(&idp, &maya, "google", "/").await;
    let mut claims = visit.claims(&idp, "maya");
    claims["hd"] = json!("other.test");
    let path = visit.agree(&idp, sign(key(), &head(), &claims));
    admin.call("DELETE", "/sso/settings/google", Value::Null).await.ok();
    let mut other = server.stranger();
    let forced = format!("{path}&provider=microsoft");
    assert_eq!(visit.back(&mut other, &forced).await, "/?sso=unavailable");
    assert_eq!(other.cookie, None);

    // Microsoft accounts need no domain, because the tenant is checked.
    let end = visit_at(&idp, &mut other, "microsoft", "ann", |_| {}).await;
    assert_eq!(end, "/reports/1");
    // Another service never opens the account of the first, even with the same username.
    let same = |c: &mut Value| c["preferred_username"] = json!("maya");
    let end = visit_at(&idp, &mut server.stranger(), "microsoft", "maya-ms", same).await;
    assert_eq!(end, "/?sso=name_taken");
    let tenant = |c: &mut Value| c["iss"] = json!("https://login.microsoftonline.com/x/v2.0");
    let end = visit_at(&idp, &mut other, "microsoft", "ann", tenant).await;
    assert_eq!(end, "/?sso=failed");

    // Someone with a password connects the provider of their choice.
    let link = json!({"provider": "microsoft", "password": PASSWORD});
    let reply = admin.post("/sso/link", link).await;
    let visit = Visit::new(&idp, &text(&reply.json()), &reply);
    let path = visit.agree(&idp, sign(key(), &head(), &visit.claims(&idp, "boss")));
    let mut admin = admin;
    assert_eq!(visit.back(&mut admin, &path).await, "/?sso=linked");
}

#[tokio::test]
async fn zoho_accounts() {
    let idp = Idp::start().await;
    let server = idp.open_server("sso_zoho").await;
    let admin = server.user("boss", Role::Admin, true).await;
    admin.put("/sso/settings", setup("zoho")).await.ok();
    let mut maya = server.stranger();
    // As in Zoho's documentation: no username, no nonce, and an issuer without its scheme.
    let bare = idp.url.strip_prefix("http://").unwrap().to_owned();
    let base = |c: &mut Value| {
        let claims = c.as_object_mut().unwrap();
        claims.remove("preferred_username");
        claims.remove("nonce");
        c["iss"] = json!(bare);
        c["azp"] = json!("niral");
        c["email"] = json!("maya@Example.com");
        c["email_verified"] = json!(true);
    };
    assert_eq!(visit_at(&idp, &mut maya, "zoho", "7.1", base).await, "/reports/1");
    let me = maya.get("/me").await.ok();
    assert_eq!((&me["username"], &me["role"]), (&json!("maya@Example.com"), &json!("viewer")));

    // The same person, also when Zoho follows the standard more closely.
    let full = |c: &mut Value| {
        let nonce = c["nonce"].clone();
        base(c);
        c["nonce"] = nonce;
        c["iss"] = json!(idp.url);
    };
    let mut again = server.stranger();
    assert_eq!(visit_at(&idp, &mut again, "zoho", "7.1", full).await, "/reports/1");
    assert_eq!(again.get("/me").await.ok()["id"], me["id"]);

    let now = chrono::Utc::now().timestamp();
    let mut client = server.stranger();
    for (claim, value, end) in [
        ("iss", json!("accounts.zoho.evil.test"), "failed"),
        ("iss", json!(format!("https://{bare}")), "failed"),
        ("aud", json!("another-app"), "failed"),
        ("aud", json!(["niral", "another-app"]), "failed"),
        ("azp", json!("another-app"), "failed"),
        ("exp", json!(now - 1), "failed"),
        ("nonce", json!("another"), "failed"),
        ("sub", json!(""), "failed"),
        ("email_verified", json!(false), "failed"),
        ("email_verified", Value::Null, "failed"),
        ("email", Value::Null, "failed"),
        ("email", json!("x@evil.test"), "wrong_domain"),
        ("email", json!("x@example.com.evil.test"), "wrong_domain"),
        ("email", json!("x@example.com@evil.test"), "wrong_domain"),
        ("email", json!("example.com"), "wrong_domain"),
    ] {
        let change = |c: &mut Value| {
            base(c);
            c[claim] = value.clone();
        };
        let got = visit_at(&idp, &mut client, "zoho", "8", change).await;
        assert_eq!(got, format!("/?sso={end}"), "{claim}: {value}");
    }

    let visit = Visit::start_at(&idp, &client, "zoho", "/").await;
    let mut claims = visit.claims(&idp, "7.1");
    base(&mut claims);
    let good = sign(key(), &head(), &claims);
    let parts: Vec<_> = good.split('.').collect();
    let none = URL_SAFE_NO_PAD.encode(json!({"alg": "none"}).to_string());
    for (what, token) in [
        ("another key", sign(&make_key("one"), &head(), &claims)),
        ("a key nobody knows", sign(key(), &json!({"alg": "RS256", "kid": "x"}), &claims)),
        ("unsigned", format!("{none}.{}.", parts[1])),
        ("unsigned, with the signature", format!("{none}.{}.{}", parts[1], parts[2])),
        ("another method", sign(key(), &json!({"alg": "HS256", "kid": "one"}), &claims)),
        ("too many parts", format!("{good}.x")),
        ("nonsense", "x".into()),
    ] {
        let path = visit.agree(&idp, token);
        assert_eq!(visit.back(&mut client, &path).await, "/?sso=failed", "{what}");
    }
    assert_eq!(client.cookie, None);

    // Zoho changes its keys.
    let new = make_key("two");
    *idp.keys.lock().unwrap() = vec![json!(new.as_verification_key())];
    let token = sign(&new, &json!({"alg": "RS256", "kid": "two"}), &claims);
    let path = visit.agree(&idp, token);
    assert_eq!(visit.back(&mut client, &path).await, "/");
    // Each code works once, and only with the proof of who asked for it.
    assert_eq!(visit.back(&mut client, &path).await, "/?sso=failed");
}
