//! Signing in, sessions, and user accounts.

use crate::error::{ApiError, ApiResult};
use crate::{App, crypto};
use axum::Json;
use axum::extract::{FromRequestParts, Path, Request, State};
use axum::http::header::{COOKIE, ORIGIN, SET_COOKIE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{AppendHeaders, IntoResponse, Response};
use reporter_engine::Person;
use serde::{Deserialize, Serialize};
use sqlx::types::Uuid;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const COOKIE_NAME: &str = "reporter_session";
/// Also how long single sign-on counts for AI tools and API keys.
pub const SESSION_HOURS: i32 = 12;
const MAX_FAILURES: usize = 10;
const FAILURE_WINDOW: Duration = Duration::from_secs(15 * 60);

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum Role {
    Admin,
    Designer,
    Viewer,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, Serialize, sqlx::FromRow)]
pub struct User {
    pub id: Uuid,
    pub username: String,
    pub display_name: String,
    pub role: Role,
    pub can_write_code: bool,
    pub disabled: bool,
    pub has_password: bool,
    /// Can sign in through the identity provider.
    pub linked: bool,
}

const USER_COLUMNS: &str = "id, username, display_name, role, can_write_code, disabled,
    password_hash IS NOT NULL AS has_password, oidc_subject IS NOT NULL AS linked";

/// For work done while nobody is signed in. Check `disabled` before acting for them.
pub async fn find_user(app: &App, id: Uuid) -> ApiResult<User> {
    let sql = format!("SELECT {USER_COLUMNS} FROM users WHERE id = $1");
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_one(&app.db).await?)
}

/// The person for whom a program works, if they may still sign in. Read again for every request, so
/// that a change of the account counts at once. `confirmed` is whether single sign-on said within
/// the last `SESSION_HOURS` who they are.
pub async fn still_allowed(app: &App, id: Uuid, confirmed: bool) -> ApiResult<User> {
    let user = find_user(app, id).await?;
    if user.disabled {
        return Err(ApiError::SignedOut);
    }
    // Only the provider knows whether they may still sign in, as with a session in the browser.
    if !user.has_password && !confirmed {
        return Err(ApiError::Forbidden(format!(
            "sign in to Niral in the browser again. Without a password, this works for \
             {SESSION_HOURS} hours after each single sign-on"
        )));
    }
    Ok(user)
}

impl User {
    pub fn is_admin(&self) -> bool {
        self.role == Role::Admin
    }

    /// Whether SQL and scripts may be written or changed.
    pub fn writes_code(&self) -> bool {
        self.is_admin() || (self.role == Role::Designer && self.can_write_code)
    }

    /// What reports may know about them.
    pub async fn person(&self, app: &App) -> ApiResult<Person> {
        let sql = "SELECT name FROM groups JOIN group_members ON group_id = id
                   WHERE user_id = $1 ORDER BY lower(name)";
        Ok(Person {
            name: self.display_name.clone(),
            username: self.username.clone(),
            groups: sqlx::query_scalar(sql).bind(self.id).fetch_all(&app.db).await?,
        })
    }

    pub fn need_admin(&self) -> ApiResult<()> {
        if self.is_admin() {
            Ok(())
        } else {
            Err(ApiError::Forbidden("only an admin can do this".into()))
        }
    }
}

/// Taking a `User` as a handler argument is what requires a session.
impl FromRequestParts<Arc<App>> for User {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> ApiResult<Self> {
        signed_in(app, &parts.headers).await
    }
}

pub async fn signed_in(app: &App, headers: &HeaderMap) -> ApiResult<User> {
    let token = cookie(headers, COOKIE_NAME).ok_or(ApiError::SignedOut)?;
    // Being active keeps a session alive, up to its end if it has one.
    let sql = format!(
        "WITH s AS (
            UPDATE sessions SET expires_at = LEAST(now() + make_interval(hours => $2), ends_at)
            WHERE token_hash = $1 AND expires_at > now() RETURNING user_id
        )
        SELECT {USER_COLUMNS} FROM users JOIN s ON s.user_id = users.id WHERE NOT disabled"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(crypto::hash_token(token))
        .bind(SESSION_HOURS)
        .fetch_optional(&app.db)
        .await?
        .ok_or(ApiError::SignedOut)
}

pub fn cookie<'h>(headers: &'h HeaderMap, wanted: &str) -> Option<&'h str> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|pair| {
            let (name, value) = pair.trim().split_once('=')?;
            (name == wanted).then_some(value)
        })
}

fn session_cookie(app: &App, value: &str, seconds: i32) -> (HeaderName, String) {
    let secure = if app.config.secure_cookies() { "; Secure" } else { "" };
    let rules = format!("Path=/; HttpOnly; SameSite=Lax; Max-Age={seconds}{secure}");
    (SET_COOKIE, format!("{COOKIE_NAME}={value}; {rules}"))
}

/// Signs someone in, and returns the cookie for their browser. With `by_provider`, being
/// active does not make the session longer: the provider must confirm them again.
pub async fn start_session(
    app: &App,
    user: Uuid,
    by_provider: bool,
) -> ApiResult<(HeaderName, String)> {
    let (token, token_hash) = crypto::new_token().map_err(ApiError::Internal)?;
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, expires_at, ends_at)
         VALUES ($1, $2, now() + make_interval(hours => $3),
                 CASE WHEN $4 THEN now() + make_interval(hours => $3) END)",
    )
    .bind(token_hash)
    .bind(user)
    .bind(SESSION_HOURS)
    .bind(by_provider)
    .execute(&app.db)
    .await?;
    if by_provider {
        let sql = "UPDATE users SET confirmed_at = now() WHERE id = $1";
        sqlx::query(sql).bind(user).execute(&app.db).await?;
    }
    Ok(session_cookie(app, &token, SESSION_HOURS * 3600))
}

/// Refuses changes requested by pages on other sites. Browsers always send `Origin` with
/// such requests, so one without it did not come from our own page either.
pub async fn check_origin(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    if !matches!(*request.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        let origin = request.headers().get(ORIGIN).and_then(|v| v.to_str().ok());
        if origin != Some(app.config.public_url.as_str()) {
            return ApiError::Forbidden("the request came from another site".into())
                .into_response();
        }
    }
    next.run(request).await
}

/// Counts recent attempts with a wrong password per username. In memory: a restart forgives.
#[derive(Default)]
pub struct Failures(Mutex<HashMap<String, Vec<Instant>>>);

impl Failures {
    /// Counts as a failure until `clear`, because checking a password takes a while. Otherwise
    /// many guesses at the same moment would all find that nobody has failed yet.
    fn attempt(&self, username: &str) -> ApiResult<()> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|_, times| {
            times.retain(|t| t.elapsed() < FAILURE_WINDOW);
            !times.is_empty()
        });
        if all.get(username).is_some_and(|times| times.len() >= MAX_FAILURES) {
            return Err(ApiError::TooMany("too many failed attempts; wait 15 minutes".into()));
        }
        all.entry(username.to_owned()).or_default().push(Instant::now());
        Ok(())
    }

    fn clear(&self, username: &str) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).remove(username);
    }
}

async fn verify(
    app: &App,
    username: &str,
    password: String,
    hash: Option<String>,
) -> ApiResult<bool> {
    app.failures.attempt(username)?;
    // Each check uses 19 MB, so only a few may run at once.
    let _permit = app.hashing.acquire().await.map_err(|e| ApiError::Internal(e.to_string()))?;
    let matches =
        tokio::task::spawn_blocking(move || crypto::verify_password(&password, hash.as_deref()))
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    if matches {
        app.failures.clear(username);
    }
    Ok(matches)
}

async fn hash(app: &App, password: String) -> ApiResult<String> {
    if password.chars().count() < 10 {
        return Err(ApiError::Invalid("the password needs at least 10 characters".into()));
    }
    if password.len() > 1000 {
        return Err(ApiError::Invalid("the password is too long".into()));
    }
    let _permit = app.hashing.acquire().await.map_err(|e| ApiError::Internal(e.to_string()))?;
    tokio::task::spawn_blocking(move || crypto::hash_password(&password))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map_err(ApiError::Internal)
}

#[derive(Deserialize)]
pub struct SignIn {
    username: String,
    password: String,
}

pub async fn sign_in(State(app): State<Arc<App>>, Json(form): Json<SignIn>) -> ApiResult<Response> {
    let wrong = || ApiError::Invalid("the username or password is wrong".into());
    if form.username.len() > 200 || form.password.len() > 1000 {
        return Err(wrong());
    }
    let key = form.username.trim().to_lowercase();
    let sql = "SELECT id, password_hash FROM users WHERE lower(username) = $1 AND NOT disabled";
    let found: Option<(Uuid, Option<String>)> =
        sqlx::query_as(sql).bind(&key).fetch_optional(&app.db).await?;
    let (id, hash) = found.unzip();
    let matches = verify(&app, &key, form.password, hash.flatten()).await?;
    let (Some(id), true) = (id, matches) else { return Err(wrong()) };
    let session = start_session(&app, id, false).await?;
    Ok((StatusCode::NO_CONTENT, AppendHeaders([session])).into_response())
}

pub async fn sign_out(State(app): State<Arc<App>>, headers: HeaderMap) -> ApiResult<Response> {
    if let Some(token) = cookie(&headers, COOKIE_NAME) {
        sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
            .bind(crypto::hash_token(token))
            .execute(&app.db)
            .await?;
    }
    let gone = session_cookie(&app, "", 0);
    Ok((StatusCode::NO_CONTENT, AppendHeaders([gone])).into_response())
}

pub async fn me(user: User) -> Json<User> {
    Json(user)
}

#[derive(Deserialize)]
pub struct ChangePassword {
    current: String,
    new: String,
}

pub async fn change_password(
    State(app): State<Arc<App>>,
    user: User,
    headers: HeaderMap,
    Json(form): Json<ChangePassword>,
) -> ApiResult<StatusCode> {
    need_password(&app, &user, form.current).await?;
    let hash = hash(&app, form.new).await?;
    let keep = cookie(&headers, COOKIE_NAME).map(crypto::hash_token);
    set_password(&app, user.id, &hash, keep).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Asks someone who is signed in for their password again.
pub async fn need_password(app: &App, user: &User, password: String) -> ApiResult<()> {
    if !user.has_password {
        return Err(ApiError::Invalid("this account has no password".into()));
    }
    let key = user.username.to_lowercase();
    let current: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1")
            .bind(user.id)
            .fetch_one(&app.db)
            .await?;
    if password.len() > 1000 || !verify(app, &key, password, current).await? {
        return Err(ApiError::Invalid("the current password is wrong".into()));
    }
    Ok(())
}

/// Also signs the user out everywhere, except for the session in `keep`, and ends their API keys and
/// the access of their AI tools.
async fn set_password(app: &App, id: Uuid, hash: &str, keep: Option<Vec<u8>>) -> ApiResult<()> {
    let mut tx = app.db.begin().await?;
    sqlx::query("UPDATE users SET password_hash = $2 WHERE id = $1")
        .bind(id)
        .bind(hash)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND token_hash IS DISTINCT FROM $2")
        .bind(id)
        .bind(keep)
        .execute(&mut *tx)
        .await?;
    crate::ai::access::end_all(&mut tx, id).await?;
    Ok(tx.commit().await?)
}

/// For admins. Others who may invite people to a folder ask that folder.
pub async fn list_users(State(app): State<Arc<App>>, user: User) -> ApiResult<Json<Vec<User>>> {
    user.need_admin()?;
    let sql = format!("SELECT {USER_COLUMNS} FROM users ORDER BY lower(username)");
    Ok(Json(sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_all(&app.db).await?))
}

#[derive(Deserialize)]
pub struct NewUser {
    pub username: String,
    pub display_name: String,
    pub password: String,
    pub role: Role,
    #[serde(default)]
    pub can_write_code: bool,
}

pub async fn insert_user(app: &App, new: NewUser) -> ApiResult<Uuid> {
    let username = crate::access::name(&new.username)?;
    let hash = hash(app, new.password).await?;
    let sql = "INSERT INTO users (username, display_name, password_hash, role, can_write_code)
               VALUES ($1, $2, $3, $4, $5) RETURNING id";
    let id = sqlx::query_scalar(sql)
        .bind(&username)
        .bind(if new.display_name.trim().is_empty() { &username } else { new.display_name.trim() })
        .bind(hash)
        .bind(new.role)
        .bind(new.can_write_code)
        .fetch_one(&app.db)
        .await?;
    Ok(id)
}

pub async fn create_user(
    State(app): State<Arc<App>>,
    user: User,
    Json(new): Json<NewUser>,
) -> ApiResult<Json<Uuid>> {
    user.need_admin()?;
    Ok(Json(insert_user(&app, new).await?))
}

#[derive(Deserialize)]
pub struct UserUpdate {
    display_name: String,
    role: Role,
    can_write_code: bool,
    disabled: bool,
    /// Sets a new password when present.
    password: Option<String>,
    /// Ends signing in through the identity provider.
    #[serde(default)]
    unlink: bool,
}

pub async fn update_user(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
    Json(update): Json<UserUpdate>,
) -> ApiResult<StatusCode> {
    user.need_admin()?;
    if id == user.id && (update.disabled || update.role != Role::Admin) {
        return Err(ApiError::Invalid("you cannot remove your own admin access".into()));
    }
    let hash = match update.password {
        Some(password) => Some(hash(&app, password).await?),
        None => None,
    };
    if update.unlink && hash.is_none() && !find_user(&app, id).await?.has_password {
        return Err(ApiError::Invalid(
            "set a password too, or this person could no longer sign in".into(),
        ));
    }
    let sql = "UPDATE users SET display_name = $2, role = $3, can_write_code = $4, disabled = $5
               WHERE id = $1 RETURNING id";
    let _: Uuid = sqlx::query_scalar(sql)
        .bind(id)
        .bind(update.display_name)
        .bind(update.role)
        .bind(update.can_write_code)
        .bind(update.disabled)
        .fetch_one(&app.db)
        .await?;
    if update.role == Role::Viewer {
        // They would come back unnoticed if this person became a designer again.
        let sql = "DELETE FROM connection_grants WHERE user_id = $1";
        sqlx::query(sql).bind(id).execute(&app.db).await?;
    }
    if update.disabled {
        sqlx::query("DELETE FROM sessions WHERE user_id = $1").bind(id).execute(&app.db).await?;
        crate::ai::access::end_all(&mut *app.db.acquire().await?, id).await?;
    }
    if let Some(hash) = hash {
        set_password(&app, id, &hash, None).await?;
    }
    if update.unlink {
        let sql = "UPDATE users SET oidc_issuer = NULL, oidc_subject = NULL WHERE id = $1";
        sqlx::query(sql).bind(id).execute(&app.db).await?;
        // Sessions with an end came from the provider.
        sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND ends_at IS NOT NULL")
            .bind(id)
            .execute(&app.db)
            .await?;
        crate::ai::access::end_all(&mut *app.db.acquire().await?, id).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}
