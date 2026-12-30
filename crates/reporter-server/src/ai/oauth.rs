//! Signing in AI tools with the browser: OAuth 2.1 for programs without a secret. A tool registers
//! itself, sends the person to our page, and collects its tokens once they have agreed.

use super::access::{SCOPE, need_designer};
use super::address;
use super::settings::Row;
use crate::auth::User;
use crate::error::{ApiError, ApiResult};
use crate::{App, crypto};
use axum::extract::rejection::{FormRejection, JsonRejection};
use axum::extract::{Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Form, Json};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::types::Uuid;
use std::sync::Arc;

/// After this, a person must agree again.
const AGREED_DAYS: i32 = 30;
const ACCESS_SECONDS: i32 = 3600;
const CODE_SECONDS: i32 = 300;
/// Several windows of a tool can ask for new tokens with the same old one at once.
const GRACE_SECONDS: i32 = 30;
/// Registrations that nobody has agreed to yet. The oldest make room for new ones.
const MOST_UNUSED: i64 = 1000;

/// An answer in the form that OAuth prescribes.
fn refuse(status: StatusCode, error: &str, why: impl Into<String>) -> Response {
    let body = json!({"error": error, "error_description": why.into()});
    (status, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

fn wrong(error: &str, why: impl Into<String>) -> Response {
    refuse(StatusCode::BAD_REQUEST, error, why)
}

fn failed(error: ApiError) -> Response {
    match error {
        ApiError::NotFound => error.into_response(),
        other => {
            tracing::error!("{other}");
            refuse(StatusCode::INTERNAL_SERVER_ERROR, "server_error", "something went wrong")
        }
    }
}

async fn need_on(app: &App) -> ApiResult<()> {
    if Row::load(app).await?.mcp_enabled { Ok(()) } else { Err(ApiError::NotFound) }
}

/// What this server can do, for tools that want to sign in.
pub async fn metadata(State(app): State<Arc<App>>) -> ApiResult<Json<Value>> {
    need_on(&app).await?;
    let url = &app.config.public_url;
    Ok(Json(json!({
        "issuer": url,
        "authorization_endpoint": format!("{url}/oauth/authorize"),
        "token_endpoint": format!("{url}/oauth/token"),
        "registration_endpoint": format!("{url}/oauth/register"),
        "revocation_endpoint": format!("{url}/oauth/revoke"),
        "scopes_supported": [SCOPE],
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_methods_supported": ["none"],
        "revocation_endpoint_auth_methods_supported": ["none"],
        "code_challenge_methods_supported": ["S256"],
        "authorization_response_iss_parameter_supported": true
    })))
}

/// The person's own computer, where any port will do.
fn is_loopback(url: &Url) -> bool {
    url.scheme() == "http" && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}

/// Codes are only sent to the person's own computer or over an encrypted connection.
fn target(text: &str) -> Option<Url> {
    let url = Url::parse(text).ok()?;
    let plain = url.fragment().is_none() && url.username().is_empty() && url.password().is_none();
    let safe = is_loopback(&url) || (url.scheme() == "https" && url.host_str().is_some());
    (plain && safe && text.len() <= 2000).then_some(url)
}

/// Whether `given` is one of the registered addresses. Programs on the person's own computer
/// get another port every time.
fn is_registered(given: &str, registered: &[String]) -> bool {
    let without_port = |text: &str| {
        let mut url = target(text).filter(is_loopback)?;
        url.set_port(None).ok()?;
        Some(url)
    };
    registered.iter().any(|known| {
        known == given || without_port(given).is_some_and(|url| without_port(known) == Some(url))
    })
}

#[derive(Deserialize)]
pub struct Registration {
    redirect_uris: Vec<String>,
    client_name: Option<String>,
}

pub async fn register(
    State(app): State<Arc<App>>,
    form: Result<Json<Registration>, JsonRejection>,
) -> Response {
    let form = match form {
        Ok(Json(form)) => form,
        Err(e) => return wrong("invalid_client_metadata", e.body_text()),
    };
    let uris = form.redirect_uris;
    if uris.is_empty() || uris.len() > 10 || !uris.iter().all(|u| target(u).is_some()) {
        let why = "redirect_uris must be https, or http on localhost";
        return wrong("invalid_redirect_uri", why);
    }
    let name: String = form.client_name.unwrap_or_default();
    let name: String = name.chars().filter(|c| !c.is_control()).take(100).collect();
    let name =
        if name.trim().is_empty() { "An AI tool".to_owned() } else { name.trim().to_owned() };
    match insert(&app, &name, &uris).await {
        Ok(id) => {
            let body = json!({
                "client_id": id, "client_name": name, "redirect_uris": uris,
                "grant_types": ["authorization_code", "refresh_token"],
                "response_types": ["code"], "token_endpoint_auth_method": "none", "scope": SCOPE
            });
            (StatusCode::CREATED, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
        }
        Err(e) => failed(e),
    }
}

async fn insert(app: &App, name: &str, uris: &[String]) -> ApiResult<Uuid> {
    need_on(app).await?;
    let sql = "DELETE FROM oauth_clients WHERE id IN (
        SELECT id FROM oauth_clients WHERE approved_at IS NULL
        ORDER BY created_at DESC OFFSET $1)";
    sqlx::query(sql).bind(MOST_UNUSED - 1).execute(&app.db).await?;
    let sql = "INSERT INTO oauth_clients (name, redirect_uris) VALUES ($1, $2) RETURNING id";
    Ok(sqlx::query_scalar(sql).bind(name).bind(uris).fetch_one(&app.db).await?)
}

/// What a tool asks for, in the address of our page.
#[derive(Deserialize)]
pub struct Wish {
    response_type: String,
    client_id: String,
    redirect_uri: String,
    #[serde(default)]
    code_challenge: String,
    #[serde(default)]
    code_challenge_method: String,
    state: Option<String>,
    resource: Option<String>,
}

struct Checked {
    client: Uuid,
    name: String,
    target: Url,
}

fn is_ours(app: &App, resource: &Option<String>) -> bool {
    // Older tools do not say what the token is for. There is only one thing here.
    resource.as_ref().is_none_or(|r| r.trim_end_matches('/') == address(app))
}

/// Nobody is sent anywhere unless all of this is right.
async fn check(app: &App, user: &User, wish: &Wish) -> ApiResult<Checked> {
    need_on(app).await?;
    need_designer(user)?;
    let invalid = |why: &str| ApiError::Invalid(why.into());
    let sql = "SELECT name, redirect_uris FROM oauth_clients WHERE id = $1";
    let client: Uuid = wish.client_id.parse().unwrap_or_default();
    let found: Option<(String, Vec<String>)> =
        sqlx::query_as(sql).bind(client).fetch_optional(&app.db).await?;
    let (name, uris) = found.ok_or_else(|| {
        invalid(
            "this server does not know the AI tool any more; remove its sign-in there and \
             connect it again",
        )
    })?;
    let target = target(&wish.redirect_uri).filter(|_| is_registered(&wish.redirect_uri, &uris));
    let target =
        target.ok_or_else(|| invalid("the AI tool gave an address that is not its own"))?;
    let hash = URL_SAFE_NO_PAD.decode(&wish.code_challenge).unwrap_or_default();
    if wish.response_type != "code" || wish.code_challenge_method != "S256" || hash.len() != 32 {
        return Err(invalid("the AI tool asks for a kind of sign-in that is not safe"));
    }
    if !is_ours(app, &wish.resource) {
        return Err(invalid("the AI tool wants to sign in to another server"));
    }
    Ok(Checked { client, name, target })
}

/// What a person is asked to agree to.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize)]
pub struct AiRequest {
    /// What the tool calls itself, which can be anything.
    tool: String,
    /// Where it gets its access.
    host: String,
    /// The host is the person's own computer.
    local: bool,
    days: i32,
}

pub async fn show(
    State(app): State<Arc<App>>,
    user: User,
    Query(wish): Query<Wish>,
) -> ApiResult<Json<AiRequest>> {
    let Checked { name, target, .. } = check(&app, &user, &wish).await?;
    Ok(Json(AiRequest {
        tool: name,
        host: target.host_str().unwrap_or_default().to_owned(),
        local: is_loopback(&target),
        days: AGREED_DAYS,
    }))
}

#[derive(Deserialize)]
pub struct Decision {
    agreed: bool,
    #[serde(flatten)]
    wish: Wish,
}

/// Returns the address that brings the person back to the tool.
pub async fn decide(
    State(app): State<Arc<App>>,
    user: User,
    Json(Decision { agreed, wish }): Json<Decision>,
) -> ApiResult<Json<String>> {
    let Checked { client, name, mut target } = check(&app, &user, &wish).await?;
    if agreed {
        let (code, code_hash) = crypto::new_token().map_err(ApiError::Internal)?;
        let sql = "WITH approved AS (
                UPDATE oauth_clients SET approved_at = now() WHERE id = $2 RETURNING id
            )
            INSERT INTO oauth_codes
                (code_hash, client_id, user_id, redirect_uri, challenge, expires_at)
            SELECT $1, id, $3, $4, $5, now() + make_interval(secs => $6) FROM approved";
        sqlx::query(sql)
            .bind(code_hash)
            .bind(client)
            .bind(user.id)
            .bind(&wish.redirect_uri)
            .bind(&wish.code_challenge)
            .bind(f64::from(CODE_SECONDS))
            .execute(&app.db)
            .await?;
        tracing::info!("{:?} gave access to the AI tool {name:?}", user.username);
        target.query_pairs_mut().append_pair("code", &code);
    } else {
        target.query_pairs_mut().append_pair("error", "access_denied");
    }
    if let Some(state) = &wish.state {
        target.query_pairs_mut().append_pair("state", state);
    }
    target.query_pairs_mut().append_pair("iss", &app.config.public_url);
    Ok(Json(target.into()))
}

#[derive(Deserialize)]
pub struct TokenForm {
    grant_type: String,
    client_id: Option<String>,
    code: Option<String>,
    redirect_uri: Option<String>,
    code_verifier: Option<String>,
    refresh_token: Option<String>,
    resource: Option<String>,
}

pub async fn token(
    State(app): State<Arc<App>>,
    form: Result<Form<TokenForm>, FormRejection>,
) -> Response {
    let form = match form {
        Ok(Form(form)) => form,
        Err(e) => return wrong("invalid_request", e.body_text()),
    };
    if let Err(e) = need_on(&app).await {
        return failed(e);
    }
    if !is_ours(&app, &form.resource) {
        return wrong("invalid_target", "this server only has its own address to offer");
    }
    let access = match form.grant_type.as_str() {
        "authorization_code" => collect(&app, &form).await,
        "refresh_token" => renew(&app, &form).await,
        _ => return wrong("unsupported_grant_type", "use authorization_code or refresh_token"),
    };
    let pair = match access {
        Ok(Some(access)) => pair(&app, access).await,
        Ok(None) => return wrong("invalid_grant", "it is not valid any more; sign in again"),
        Err(e) => Err(e),
    };
    match pair {
        Ok(tokens) => ([(header::CACHE_CONTROL, "no-store")], Json(tokens)).into_response(),
        Err(e) => failed(e),
    }
}

/// Exchanges a code, which works once.
async fn collect(app: &App, form: &TokenForm) -> ApiResult<Option<Uuid>> {
    let mut tx = app.db.begin().await?;
    let sql = "DELETE FROM oauth_codes WHERE code_hash = $1
        RETURNING client_id, user_id, redirect_uri, challenge, expires_at > now()";
    let code = crypto::hash_token(form.code.as_deref().unwrap_or_default());
    let found: Option<(Uuid, Uuid, String, String, bool)> =
        sqlx::query_as(sql).bind(code).fetch_optional(&mut *tx).await?;
    let Some((client, user, redirect_uri, challenge, in_time)) = found else { return Ok(None) };
    let verifier = form.code_verifier.as_deref().unwrap_or_default();
    let proved = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())) == challenge;
    let same_client = form.client_id.as_deref() == Some(client.to_string().as_str());
    let same_target = form.redirect_uri.as_ref().is_none_or(|uri| *uri == redirect_uri);
    if !(in_time && proved && same_client && same_target) {
        // It is used up all the same.
        tx.commit().await?;
        return Ok(None);
    }
    // Signing in again takes the place of the last time.
    let sql = "DELETE FROM ai_access WHERE user_id = $1 AND client_id = $2";
    sqlx::query(sql).bind(user).bind(client).execute(&mut *tx).await?;
    let sql = "INSERT INTO ai_access (user_id, client_id, name, expires_at)
        SELECT $1, id, name, now() + make_interval(days => $3) FROM oauth_clients WHERE id = $2
        RETURNING id";
    let access = sqlx::query_scalar(sql).bind(user).bind(client).bind(AGREED_DAYS);
    let access = access.fetch_optional(&mut *tx).await?;
    tx.commit().await?;
    Ok(access)
}

/// Exchanges a refresh token. One that turns up again later was stolen, or its successor was, so
/// the access ends.
async fn renew(app: &App, form: &TokenForm) -> ApiResult<Option<Uuid>> {
    let hash = crypto::hash_token(form.refresh_token.as_deref().unwrap_or_default());
    let sql = "UPDATE ai_tokens t SET used_at = coalesce(t.used_at, now()) FROM ai_access a
        WHERE t.token_hash = $1 AND t.refresh AND t.access_id = a.id AND a.expires_at > now()
        RETURNING a.id, a.client_id, t.used_at < now() - make_interval(secs => $2)";
    let found: Option<(Uuid, Option<Uuid>, bool)> = sqlx::query_as(sql)
        .bind(hash)
        .bind(f64::from(GRACE_SECONDS))
        .fetch_optional(&app.db)
        .await?;
    let Some((access, client, again)) = found else { return Ok(None) };
    if again {
        tracing::warn!("a refresh token was used again, so the access {access} ended");
        sqlx::query("DELETE FROM ai_access WHERE id = $1").bind(access).execute(&app.db).await?;
        return Ok(None);
    }
    let same = client.map(|c| c.to_string()) == form.client_id;
    Ok(same.then_some(access))
}

/// New tokens for an access.
async fn pair(app: &App, access: Uuid) -> ApiResult<Value> {
    let (token, token_hash) = crypto::new_token().map_err(ApiError::Internal)?;
    let (refresh, refresh_hash) = crypto::new_token().map_err(ApiError::Internal)?;
    let sql = "INSERT INTO ai_tokens (token_hash, access_id, refresh, expires_at)
        SELECT $2, id, false, LEAST(expires_at, now() + make_interval(secs => $4))
        FROM ai_access WHERE id = $1
        UNION ALL SELECT $3, id, true, expires_at FROM ai_access WHERE id = $1";
    sqlx::query(sql)
        .bind(access)
        .bind(token_hash)
        .bind(refresh_hash)
        .bind(f64::from(ACCESS_SECONDS))
        .execute(&app.db)
        .await?;
    Ok(json!({
        "access_token": token, "token_type": "Bearer", "expires_in": ACCESS_SECONDS,
        "refresh_token": refresh, "scope": SCOPE
    }))
}

#[derive(Deserialize)]
pub struct Revocation {
    token: String,
}

/// Signs a tool out. As prescribed, it does not say whether there was anything to end.
pub async fn revoke(
    State(app): State<Arc<App>>,
    form: Result<Form<Revocation>, FormRejection>,
) -> Response {
    let Ok(Form(form)) = form else { return wrong("invalid_request", "the token is missing") };
    let sql = "DELETE FROM ai_access WHERE client_id IS NOT NULL
        AND id = (SELECT access_id FROM ai_tokens WHERE token_hash = $1)";
    match sqlx::query(sql).bind(crypto::hash_token(&form.token)).execute(&app.db).await {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e) => failed(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_tools_may_send_people() {
        for good in [
            "http://localhost:3118/callback",
            "http://127.0.0.1/callback",
            "http://[::1]:80/",
            "https://antigravity.google/oauth-callback",
        ] {
            assert!(target(good).is_some(), "{good}");
        }
        for bad in [
            "http://example.com/callback",
            "http://localhost.example.com/",
            "https://user@example.com/",
            "https://example.com/#x",
            "cursor://callback",
            "javascript:alert(1)",
            "/callback",
        ] {
            assert!(target(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn only_the_port_may_differ_and_only_at_home() {
        let known =
            ["http://localhost:1/callback".to_owned(), "https://a.example:8443/x".to_owned()];
        for good in ["http://localhost:1/callback", "http://localhost:999/callback", &known[1]] {
            assert!(is_registered(good, &known), "{good}");
        }
        for bad in [
            "http://127.0.0.1:1/callback",
            "http://localhost:1/other",
            "http://localhost:1/callback?x=1",
            "https://a.example/x",
            "https://a.example:8443/x/",
        ] {
            assert!(!is_registered(bad, &known), "{bad}");
        }
    }
}
