//! Databases that reports may query. Only admins manage them.

use crate::App;
use crate::access::{name, need_connection};
use crate::auth::User;
use crate::content::need_unused;
use crate::error::{ApiError, ApiResult};
use crate::{crypto, load};
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use reporter_data::browse::{Place, TableDetails, TableList, TableName};
use reporter_data::{Dialect, Server, mysql, postgres, sqlite, sqlserver};
use serde::{Deserialize, Serialize};
use sqlx::types::{Json as Db, Uuid};
use std::path::PathBuf;
use std::sync::Arc;

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[cfg_attr(feature = "types", ts(rename = "ConnectionSettings"))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Settings {
    Postgres(Server),
    /// Also MariaDB.
    Mysql(Server),
    Sqlserver(Server),
    /// A file on the server, inside one of the folders in `REPORTER_SQLITE_DIRS`.
    Sqlite {
        path: PathBuf,
    },
    /// An uploaded file.
    SqliteFile {
        file: Uuid,
    },
}

impl Settings {
    pub fn dialect(&self) -> Dialect {
        match self {
            Settings::Postgres(_) => Dialect::Postgres,
            Settings::Mysql(_) => Dialect::Mysql,
            Settings::Sqlserver(_) => Dialect::Sqlserver,
            Settings::Sqlite { .. } | Settings::SqliteFile { .. } => Dialect::Sqlite,
        }
    }
}

/// A connection that is ready to use.
pub enum Target {
    Postgres { settings: Server, password: String },
    Mysql { settings: Server, password: String },
    Sqlserver { settings: Server, password: String },
    Sqlite(PathBuf),
}

impl Target {
    pub fn dialect(&self) -> Dialect {
        match self {
            Target::Postgres { .. } => Dialect::Postgres,
            Target::Mysql { .. } => Dialect::Mysql,
            Target::Sqlserver { .. } => Dialect::Sqlserver,
            Target::Sqlite(_) => Dialect::Sqlite,
        }
    }
}

pub async fn target(app: &App, id: Uuid) -> ApiResult<Target> {
    let found: Option<(Db<Settings>, Option<Vec<u8>>)> =
        sqlx::query_as("SELECT settings, secret FROM connections WHERE id = $1")
            .bind(id)
            .fetch_optional(&app.db)
            .await?;
    let (Db(settings), secret) =
        found.ok_or_else(|| ApiError::Invalid("the connection no longer exists".into()))?;
    let password = match secret {
        Some(secret) => crypto::decrypt(&app.config.secret_key, id.as_bytes(), &secret)
            .map_err(ApiError::Invalid)?,
        None => String::new(),
    };
    open(app, settings, password)
}

fn open(app: &App, settings: Settings, password: String) -> ApiResult<Target> {
    Ok(match settings {
        Settings::Postgres(settings) => Target::Postgres { settings, password },
        Settings::Mysql(settings) => Target::Mysql { settings, password },
        Settings::Sqlserver(settings) => Target::Sqlserver { settings, password },
        Settings::SqliteFile { file } => Target::Sqlite(load::file_path(app, file)),
        Settings::Sqlite { path } => {
            // Checked on every use, and after following links.
            let real = path.canonicalize();
            let allowed = |real: &PathBuf| {
                let mut dirs = app.config.sqlite_dirs.iter().filter_map(|d| d.canonicalize().ok());
                dirs.any(|dir| real.starts_with(dir))
            };
            Target::Sqlite(real.ok().filter(allowed).ok_or_else(|| {
                ApiError::Invalid(
                    "the database file is missing or outside the folders allowed on this server"
                        .into(),
                )
            })?)
        }
    })
}

async fn try_out(target: Target) -> ApiResult<()> {
    match target {
        Target::Postgres { settings, password } => postgres::test(&settings, &password).await?,
        Target::Mysql { settings, password } => mysql::test(&settings, &password).await?,
        Target::Sqlserver { settings, password } => sqlserver::test(&settings, &password).await?,
        Target::Sqlite(path) => tokio::task::spawn_blocking(move || sqlite::test(&path))
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))??,
    }
    Ok(())
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[cfg_attr(feature = "types", ts(rename = "ConnectionEntry"))]
#[derive(Serialize)]
pub struct Listed {
    id: Uuid,
    name: String,
    kind: Dialect,
    /// Only for admins. Never includes the password.
    settings: Option<Settings>,
}

impl Listed {
    /// Without its address, which is of no use to an AI model.
    pub fn brief(&self) -> serde_json::Value {
        serde_json::json!({"id": self.id, "name": self.name, "kind": self.kind})
    }
}

pub async fn list(State(app): State<Arc<App>>, user: User) -> ApiResult<Json<Vec<Listed>>> {
    let sql = "SELECT id, name, settings FROM connections c
        WHERE can_use_connection($1, c.id) ORDER BY lower(name)";
    let rows: Vec<(Uuid, String, Db<Settings>)> =
        sqlx::query_as(sql).bind(user.id).fetch_all(&app.db).await?;
    let listed = rows.into_iter().map(|(id, name, Db(settings))| Listed {
        id,
        name,
        kind: settings.dialect(),
        settings: user.is_admin().then_some(settings),
    });
    Ok(Json(listed.collect()))
}

#[derive(Deserialize)]
pub struct Form {
    name: String,
    settings: Settings,
    /// Absent keeps the stored password.
    password: Option<String>,
}

pub async fn create(
    State(app): State<Arc<App>>,
    user: User,
    Json(form): Json<Form>,
) -> ApiResult<Json<Uuid>> {
    user.need_admin()?;
    open(&app, form.settings.clone(), String::new())?;
    let id: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()").fetch_one(&app.db).await?;
    sqlx::query("INSERT INTO connections (id, name, settings, secret) VALUES ($1, $2, $3, $4)")
        .bind(id)
        .bind(name(&form.name)?)
        .bind(Db(form.settings))
        .bind(seal(&app, id, form.password)?)
        .execute(&app.db)
        .await?;
    Ok(Json(id))
}

fn seal(app: &App, id: Uuid, password: Option<String>) -> ApiResult<Option<Vec<u8>>> {
    password
        .map(|p| crypto::encrypt(&app.config.secret_key, id.as_bytes(), &p))
        .transpose()
        .map_err(ApiError::Internal)
}

pub async fn update(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
    Json(form): Json<Form>,
) -> ApiResult<StatusCode> {
    user.need_admin()?;
    open(&app, form.settings.clone(), String::new())?;
    let (Db(old), has_secret): (Db<Settings>, bool) =
        sqlx::query_as("SELECT settings, secret IS NOT NULL FROM connections WHERE id = $1")
            .bind(id)
            .fetch_one(&app.db)
            .await?;
    // Otherwise a stored password could be sent to a server of someone's choosing.
    if has_secret && form.password.is_none() && old != form.settings {
        return Err(ApiError::Invalid("enter the password again to change where it goes".into()));
    }
    sqlx::query(
        "UPDATE connections SET name = $2, settings = $3, secret = coalesce($4, secret) WHERE id = $1",
    )
    .bind(id)
    .bind(name(&form.name)?)
    .bind(Db(form.settings))
    .bind(seal(&app, id, form.password)?)
    .execute(&app.db)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    user.need_admin()?;
    need_unused(&app, id).await?;
    sqlx::query("DELETE FROM connections WHERE id = $1").bind(id).execute(&app.db).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn test(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    user.need_admin()?;
    try_out(target(&app, id).await?).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Runs `ask` with a way to look at the database. SQLite would block the other requests.
async fn look<T: Send + 'static>(
    app: &App,
    id: Uuid,
    ask: impl AsyncFnOnce(Place<'_>) -> Result<T, reporter_data::DataError> + Send + 'static,
) -> ApiResult<T> {
    let (dialect, server, password) = match target(app, id).await? {
        Target::Postgres { settings, password } => (Dialect::Postgres, settings, password),
        Target::Mysql { settings, password } => (Dialect::Mysql, settings, password),
        Target::Sqlserver { settings, password } => (Dialect::Sqlserver, settings, password),
        Target::Sqlite(path) => {
            let handle = tokio::runtime::Handle::current();
            let work = move || handle.block_on(ask(Place::File(&path)));
            let done = tokio::task::spawn_blocking(work).await;
            return Ok(done.map_err(|e| ApiError::Internal(e.to_string()))??);
        }
    };
    Ok(ask(Place::Server { dialect, server: &server, password: &password }).await?)
}

/// The tables that a query can be put together from.
pub async fn tables(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<TableList>> {
    need_connection(&app, &user, id).await?;
    look(&app, id, async |place| place.tables().await).await.map(Json)
}

pub async fn table(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
    Query(table): Query<TableName>,
) -> ApiResult<Json<TableDetails>> {
    need_connection(&app, &user, id).await?;
    look(&app, id, async move |place| place.table(&table).await).await.map(Json)
}

/// Who may design with a connection.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize, Deserialize)]
pub struct ConnectionGrants {
    users: Vec<Uuid>,
    groups: Vec<Uuid>,
}

pub async fn grants(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<ConnectionGrants>> {
    user.need_admin()?;
    let users = "SELECT user_id FROM connection_grants WHERE connection_id = $1";
    let groups = "SELECT group_id FROM connection_group_grants WHERE connection_id = $1";
    Ok(Json(ConnectionGrants {
        users: sqlx::query_scalar(users).bind(id).fetch_all(&app.db).await?,
        groups: sqlx::query_scalar(groups).bind(id).fetch_all(&app.db).await?,
    }))
}

pub async fn set_grants(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
    Json(grants): Json<ConnectionGrants>,
) -> ApiResult<StatusCode> {
    user.need_admin()?;
    let mut tx = app.db.begin().await?;
    for sql in [
        "DELETE FROM connection_grants WHERE connection_id = $1",
        "DELETE FROM connection_group_grants WHERE connection_id = $1",
    ] {
        sqlx::query(sql).bind(id).execute(&mut *tx).await?;
    }
    for (sql, chosen) in [
        (
            "INSERT INTO connection_grants SELECT $1, id FROM users
             WHERE id = ANY($2) AND role = 'designer'",
            grants.users,
        ),
        (
            "INSERT INTO connection_group_grants SELECT $1, id FROM groups WHERE id = ANY($2)",
            grants.groups,
        ),
    ] {
        sqlx::query(sql).bind(id).bind(chosen).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
