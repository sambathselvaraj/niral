//! API keys, with which programs run published reports for the person who made them.

use crate::access::{Access, name, need_folder};
use crate::auth::{SESSION_HOURS, User, still_allowed};
use crate::content::need_report;
use crate::error::{ApiError, ApiResult};
use crate::{App, crypto};
use axum::Json;
use axum::extract::{FromRequestParts, Path, State};
use axum::http::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::types::Uuid;
use std::collections::HashSet;
use std::sync::Arc;

pub const MOST_KEYS: i64 = 20;
const MOST_DAYS: i32 = 365;
const MOST_FOLDERS: usize = 100;

/// The token that a program sends along.
pub fn bearer(headers: &HeaderMap) -> Option<&str> {
    let (kind, token) = headers.get(AUTHORIZATION)?.to_str().ok()?.split_once(' ')?;
    kind.eq_ignore_ascii_case("bearer").then_some(token.trim())
}

/// A program with a key. Taking this as a handler argument is what requires one: the session of a
/// browser does not count, so pages on other sites can do nothing here.
pub struct Caller {
    pub user: User,
    pub key: Uuid,
}

impl FromRequestParts<Arc<App>> for Caller {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, Response> {
        let found = match bearer(&parts.headers) {
            Some(key) => caller(app, key).await,
            None => Err(ApiError::SignedOut),
        };
        found.map_err(|e| match e {
            ApiError::SignedOut => {
                let message = "send an API key that works, as Authorization: Bearer YOUR_KEY";
                let body = Json(json!({"error": message, "problems": []}));
                (StatusCode::UNAUTHORIZED, [(WWW_AUTHENTICATE, "Bearer")], body).into_response()
            }
            other => other.into_response(),
        })
    }
}

async fn caller(app: &App, key: &str) -> ApiResult<Caller> {
    let sql = "UPDATE api_keys k SET last_used_at = now() FROM users u
        WHERE k.token_hash = $1 AND k.expires_at > now() AND k.user_id = u.id
        RETURNING k.id, u.id, coalesce(u.confirmed_at > now() - make_interval(hours => $2), false)";
    let found: Option<(Uuid, Uuid, bool)> = sqlx::query_as(sql)
        .bind(crypto::hash_token(key))
        .bind(SESSION_HOURS)
        .fetch_optional(&app.db)
        .await?;
    let (key, user, confirmed) = found.ok_or(ApiError::SignedOut)?;
    Ok(Caller { user: still_allowed(app, user, confirmed).await?, key })
}

impl Caller {
    /// A report outside the folders of the key is reported as missing, as for its owner.
    pub async fn need_report(&self, app: &App, report: Uuid) -> ApiResult<()> {
        need_report(app, &self.user, report, Access::View).await?;
        let sql = "WITH RECURSIVE up AS (
                SELECT f.id, f.parent_id FROM folders f JOIN reports r ON r.folder_id = f.id
                WHERE r.id = $2
                UNION
                SELECT f.id, f.parent_id FROM folders f JOIN up ON f.id = up.parent_id
            )
            SELECT NOT limited OR EXISTS (
                SELECT FROM api_key_folders JOIN up ON folder_id = up.id WHERE key_id = $1
            ) FROM api_keys WHERE id = $1";
        let allowed: bool =
            sqlx::query_scalar(sql).bind(self.key).bind(report).fetch_one(&app.db).await?;
        if allowed { Ok(()) } else { Err(ApiError::NotFound) }
    }
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize, sqlx::FromRow)]
pub struct ApiKey {
    id: Uuid,
    name: String,
    /// The names of the folders that it is limited to, or null.
    folders: Option<Vec<String>>,
    created_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    last_used_at: Option<DateTime<Utc>>,
}

/// People see only their own.
pub async fn list(State(app): State<Arc<App>>, user: User) -> ApiResult<Json<Vec<ApiKey>>> {
    let sql = "SELECT id, name, created_at, expires_at, last_used_at,
            CASE WHEN limited THEN ARRAY(
                SELECT f.name FROM api_key_folders JOIN folders f ON f.id = folder_id
                WHERE key_id = k.id AND folder_access($1, f.id) IS NOT NULL ORDER BY lower(f.name)
            ) END AS folders
        FROM api_keys k WHERE user_id = $1 AND expires_at > now() ORDER BY created_at DESC";
    Ok(Json(sqlx::query_as(sql).bind(user.id).fetch_all(&app.db).await?))
}

#[derive(Deserialize)]
pub struct NewKey {
    name: String,
    days: i32,
    /// Everything that the person can run if absent.
    folders: Option<HashSet<Uuid>>,
}

pub fn check_days(days: i32) -> ApiResult<()> {
    if (1..=MOST_DAYS).contains(&days) {
        return Ok(());
    }
    Err(ApiError::Invalid(format!("a key can last 1 to {MOST_DAYS} days")))
}

/// Makes a key and returns it. It cannot be shown again.
pub async fn create(
    State(app): State<Arc<App>>,
    user: User,
    Json(form): Json<NewKey>,
) -> ApiResult<Json<String>> {
    let name = name(&form.name)?;
    check_days(form.days)?;
    if form.folders.as_ref().is_some_and(|f| f.is_empty() || f.len() > MOST_FOLDERS) {
        return Err(ApiError::Invalid(format!("choose 1 to {MOST_FOLDERS} folders")));
    }
    for folder in form.folders.iter().flatten() {
        need_folder(&app, &user, *folder, Access::View).await?;
    }
    let sql = "SELECT count(*) FROM api_keys WHERE user_id = $1 AND expires_at > now()";
    let keys: i64 = sqlx::query_scalar(sql).bind(user.id).fetch_one(&app.db).await?;
    if keys >= MOST_KEYS {
        return Err(ApiError::Invalid(format!("you have {MOST_KEYS} keys; remove one first")));
    }
    let (token, _) = crypto::new_token().map_err(ApiError::Internal)?;
    // The first part tells people, and programs that look for leaked keys, what it is.
    let key = format!("niral_run_{token}");
    let sql = "WITH k AS (
            INSERT INTO api_keys (user_id, name, token_hash, limited, expires_at)
            VALUES ($1, $2, $3, $4 IS NOT NULL, now() + make_interval(days => $5)) RETURNING id
        )
        INSERT INTO api_key_folders (key_id, folder_id) SELECT k.id, f FROM k, unnest($4) f";
    sqlx::query(sql)
        .bind(user.id)
        .bind(&name)
        .bind(crypto::hash_token(&key))
        .bind(form.folders.map(Vec::from_iter))
        .bind(form.days)
        .execute(&app.db)
        .await?;
    tracing::info!("{:?} made the API key {name:?} for running reports", user.username);
    Ok(Json(key))
}

pub async fn end(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    let sql = "DELETE FROM api_keys WHERE id = $1 AND user_id = $2";
    let done = sqlx::query(sql).bind(id).bind(user.id).execute(&app.db).await?;
    if done.rows_affected() == 0 { Err(ApiError::NotFound) } else { Ok(StatusCode::NO_CONTENT) }
}
