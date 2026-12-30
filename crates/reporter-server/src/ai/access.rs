//! What may act for a person besides their browser: API keys, and AI tools they agreed to.

use super::settings::Row;
use crate::access::name;
use crate::auth::{Role, SESSION_HOURS, User, find_user};
use crate::error::{ApiError, ApiResult};
use crate::{App, crypto};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::types::Uuid;
use std::sync::Arc;

/// There is only one: designing reports with everything that the person may do.
pub const SCOPE: &str = "reports";

const MOST_KEYS: i64 = 20;
const MOST_DAYS: i32 = 365;

/// The person for whom a token is used.
pub async fn owner(app: &App, token: &str) -> ApiResult<User> {
    let sql = "UPDATE ai_access a SET last_used_at = now() FROM ai_tokens t, users u
        WHERE t.token_hash = $1 AND t.access_id = a.id AND NOT t.refresh
            AND t.expires_at > now() AND a.expires_at > now() AND a.user_id = u.id
        RETURNING u.id, coalesce(u.confirmed_at > now() - make_interval(hours => $2), false)";
    let found: Option<(Uuid, bool)> = sqlx::query_as(sql)
        .bind(crypto::hash_token(token))
        .bind(SESSION_HOURS)
        .fetch_optional(&app.db)
        .await?;
    let (user, confirmed) = found.ok_or(ApiError::SignedOut)?;
    // Read again for every call, so that a change of the account counts at once.
    let user = find_user(app, user).await?;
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
    need_designer(&user)?;
    Ok(user)
}

pub fn need_designer(user: &User) -> ApiResult<()> {
    if user.role == Role::Viewer {
        return Err(ApiError::Forbidden("viewers cannot design reports".into()));
    }
    Ok(())
}

/// For when somebody changes their password or may no longer sign in.
pub async fn end_all(db: &mut sqlx::PgConnection, user: Uuid) -> ApiResult<()> {
    // First what was agreed to but not collected yet. If a tool is just doing that, this waits
    // for it, and then finds the access it got.
    sqlx::query("DELETE FROM oauth_codes WHERE user_id = $1").bind(user).execute(&mut *db).await?;
    sqlx::query("DELETE FROM ai_access WHERE user_id = $1").bind(user).execute(db).await?;
    Ok(())
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize, sqlx::FromRow)]
pub struct AiAccess {
    id: Uuid,
    name: String,
    /// An API key, and not a tool that was signed in with the browser.
    is_key: bool,
    created_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    last_used_at: Option<DateTime<Utc>>,
}

/// People see only their own.
pub async fn list(State(app): State<Arc<App>>, user: User) -> ApiResult<Json<Vec<AiAccess>>> {
    let sql = "SELECT id, name, client_id IS NULL AS is_key, created_at, expires_at, last_used_at
        FROM ai_access WHERE user_id = $1 AND expires_at > now() ORDER BY created_at DESC";
    Ok(Json(sqlx::query_as(sql).bind(user.id).fetch_all(&app.db).await?))
}

#[derive(Deserialize)]
pub struct NewKey {
    name: String,
    days: i32,
}

/// Makes an API key and returns it. It cannot be shown again.
pub async fn create_key(
    State(app): State<Arc<App>>,
    user: User,
    Json(form): Json<NewKey>,
) -> ApiResult<Json<String>> {
    need_designer(&user)?;
    if !Row::load(&app).await?.mcp_enabled {
        return Err(ApiError::Invalid("an admin has not turned on access for AI tools".into()));
    }
    let name = name(&form.name)?;
    if !(1..=MOST_DAYS).contains(&form.days) {
        return Err(ApiError::Invalid(format!("a key can last 1 to {MOST_DAYS} days")));
    }
    let sql = "SELECT count(*) FROM ai_access
        WHERE user_id = $1 AND client_id IS NULL AND expires_at > now()";
    let keys: i64 = sqlx::query_scalar(sql).bind(user.id).fetch_one(&app.db).await?;
    if keys >= MOST_KEYS {
        return Err(ApiError::Invalid(format!("you have {MOST_KEYS} keys; remove one first")));
    }
    let (token, _) = crypto::new_token().map_err(ApiError::Internal)?;
    // The first part tells people, and programs that look for leaked keys, what it is.
    let key = format!("niral_{token}");
    let sql = "WITH a AS (
            INSERT INTO ai_access (user_id, name, expires_at)
            VALUES ($1, $2, now() + make_interval(days => $3)) RETURNING id, expires_at
        )
        INSERT INTO ai_tokens (token_hash, access_id, refresh, expires_at)
        SELECT $4, id, false, expires_at FROM a";
    sqlx::query(sql)
        .bind(user.id)
        .bind(&name)
        .bind(form.days)
        .bind(crypto::hash_token(&key))
        .execute(&app.db)
        .await?;
    tracing::info!("{:?} made the API key {name:?}", user.username);
    Ok(Json(key))
}

pub async fn end(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    let sql = "DELETE FROM ai_access WHERE id = $1 AND user_id = $2";
    let done = sqlx::query(sql).bind(id).bind(user.id).execute(&app.db).await?;
    if done.rows_affected() == 0 { Err(ApiError::NotFound) } else { Ok(StatusCode::NO_CONTENT) }
}
