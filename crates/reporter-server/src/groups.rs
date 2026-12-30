//! Groups of people, who can be given access together.

use crate::App;
use crate::access::name;
use crate::auth::User;
use crate::error::{ApiError, ApiResult};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use sqlx::types::Uuid;
use std::sync::Arc;

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize, sqlx::FromRow)]
pub struct UserGroup {
    id: Uuid,
    name: String,
    /// Ids of people.
    members: Vec<Uuid>,
}

pub async fn list(State(app): State<Arc<App>>, user: User) -> ApiResult<Json<Vec<UserGroup>>> {
    user.need_admin()?;
    let sql = "SELECT id, name,
            ARRAY(SELECT user_id FROM group_members WHERE group_id = groups.id) AS members
        FROM groups ORDER BY lower(name)";
    Ok(Json(sqlx::query_as(sql).fetch_all(&app.db).await?))
}

#[derive(Deserialize)]
pub struct Form {
    name: String,
    members: Vec<Uuid>,
}

pub async fn create(
    State(app): State<Arc<App>>,
    user: User,
    Json(form): Json<Form>,
) -> ApiResult<Json<Uuid>> {
    user.need_admin()?;
    let mut tx = app.db.begin().await?;
    let id = sqlx::query_scalar("INSERT INTO groups (name) VALUES ($1) RETURNING id")
        .bind(name(&form.name)?)
        .fetch_one(&mut *tx)
        .await?;
    set_members(&mut tx, id, &form.members).await?;
    tx.commit().await?;
    Ok(Json(id))
}

pub async fn update(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
    Json(form): Json<Form>,
) -> ApiResult<StatusCode> {
    user.need_admin()?;
    let mut tx = app.db.begin().await?;
    let _: Uuid = sqlx::query_scalar("UPDATE groups SET name = $2 WHERE id = $1 RETURNING id")
        .bind(id)
        .bind(name(&form.name)?)
        .fetch_one(&mut *tx)
        .await?;
    set_members(&mut tx, id, &form.members).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn set_members(tx: &mut sqlx::PgConnection, id: Uuid, members: &[Uuid]) -> ApiResult<()> {
    sqlx::query("DELETE FROM group_members WHERE group_id = $1").bind(id).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO group_members SELECT $1, id FROM users WHERE id = ANY($2)")
        .bind(id)
        .bind(members)
        .execute(tx)
        .await?;
    Ok(())
}

/// What the group was given goes with it.
pub async fn delete(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    user.need_admin()?;
    let done = sqlx::query("DELETE FROM groups WHERE id = $1").bind(id).execute(&app.db).await?;
    if done.rows_affected() == 0 { Err(ApiError::NotFound) } else { Ok(StatusCode::NO_CONTENT) }
}
