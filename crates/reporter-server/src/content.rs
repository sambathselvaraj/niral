//! Folders and what is inside them: reports, uploaded files and shared datasets.

use crate::App;
use crate::access::{Access, check_dataset, check_report, folder_access, name, need_folder};
use crate::auth::{Role, User};
use crate::connections::Settings;
use crate::error::{ApiError, ApiResult};
use crate::load::file_path;
use axum::Json;
use axum::extract::{Multipart, Path, Query, State};
use axum::http::{HeaderName, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use reporter_data::Dialect;
use reporter_data::files::FileKind;
use reporter_engine::image::{ImageData, ImageFormat};
use reporter_engine::model::{Dataset, Report, SCHEMA_VERSION, Source};
use serde::{Deserialize, Serialize};
use sqlx::types::{Json as Db, Uuid};
use std::sync::Arc;

/// Refuses to delete something that a current report or a shared dataset still names.
pub async fn need_unused(app: &App, id: Uuid) -> ApiResult<()> {
    let sql = "SELECT r.name FROM reports r JOIN report_versions v ON v.report_id = r.id
            AND v.version IN (r.latest_version, r.published_version)
            WHERE v.definition::text LIKE $1
        UNION SELECT name FROM shared_datasets WHERE definition::text LIKE $1
        UNION SELECT name FROM connections WHERE settings::text LIKE $1
        LIMIT 1";
    let user: Option<String> =
        sqlx::query_scalar(sql).bind(format!("%{id}%")).fetch_optional(&app.db).await?;
    match user {
        Some(user) => Err(ApiError::Conflict(format!("it is still used by \"{user}\""))),
        None => Ok(()),
    }
}

// Folders

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize, sqlx::FromRow)]
pub struct Folder {
    id: Uuid,
    parent_id: Option<Uuid>,
    name: String,
    can_edit: bool,
}

pub async fn folders(State(app): State<Arc<App>>, user: User) -> ApiResult<Json<Vec<Folder>>> {
    let sql = "SELECT id, parent_id, name, access = 2 AS can_edit
        FROM folders, LATERAL (SELECT folder_access($1, folders.id) AS access) a
        WHERE access > 0 ORDER BY lower(name)";
    Ok(Json(sqlx::query_as(sql).bind(user.id).fetch_all(&app.db).await?))
}

#[derive(Deserialize)]
pub struct NewFolder {
    parent_id: Option<Uuid>,
    name: String,
}

pub async fn create_folder(
    State(app): State<Arc<App>>,
    user: User,
    Json(form): Json<NewFolder>,
) -> ApiResult<Json<Uuid>> {
    match form.parent_id {
        Some(parent) => need_folder(&app, &user, parent, Access::Edit).await?,
        None => user.need_admin()?,
    }
    let sql = "INSERT INTO folders (parent_id, name) VALUES ($1, $2) RETURNING id";
    let id = sqlx::query_scalar(sql).bind(form.parent_id).bind(name(&form.name)?);
    Ok(Json(id.fetch_one(&app.db).await?))
}

#[derive(Deserialize)]
pub struct Rename {
    name: String,
}

pub async fn rename_folder(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
    Json(form): Json<Rename>,
) -> ApiResult<StatusCode> {
    need_folder(&app, &user, id, Access::Edit).await?;
    sqlx::query("UPDATE folders SET name = $2 WHERE id = $1")
        .bind(id)
        .bind(name(&form.name)?)
        .execute(&app.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Only empty folders can be deleted.
pub async fn delete_folder(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    need_folder(&app, &user, id, Access::Edit).await?;
    match sqlx::query("DELETE FROM folders WHERE id = $1").bind(id).execute(&app.db).await {
        Err(sqlx::Error::Database(e)) if e.is_foreign_key_violation() => {
            Err(ApiError::Conflict("the folder is not empty".into()))
        }
        other => other.map(|_| StatusCode::NO_CONTENT).map_err(Into::into),
    }
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct Grant {
    user_id: Uuid,
    #[cfg_attr(feature = "types", ts(type = "\"view\" | \"edit\""))]
    access: String,
}

pub async fn folder_grants(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Vec<Grant>>> {
    user.need_admin()?;
    let sql = "SELECT user_id, access FROM folder_grants WHERE folder_id = $1";
    Ok(Json(sqlx::query_as(sql).bind(id).fetch_all(&app.db).await?))
}

pub async fn set_folder_grants(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
    Json(grants): Json<Vec<Grant>>,
) -> ApiResult<StatusCode> {
    user.need_admin()?;
    if grants.iter().any(|g| !matches!(g.access.as_str(), "view" | "edit")) {
        return Err(ApiError::Invalid("access must be view or edit".into()));
    }
    let mut tx = app.db.begin().await?;
    sqlx::query("DELETE FROM folder_grants WHERE folder_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    for grant in grants {
        sqlx::query("INSERT INTO folder_grants (folder_id, user_id, access) VALUES ($1, $2, $3)")
            .bind(id)
            .bind(grant.user_id)
            .bind(grant.access)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize)]
pub struct Contents {
    reports: Vec<ReportEntry>,
    files: Vec<FileEntry>,
    datasets: Vec<DatasetEntry>,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize, sqlx::FromRow)]
struct ReportEntry {
    id: Uuid,
    name: String,
    latest_version: i32,
    published_version: Option<i32>,
    updated_at: DateTime<Utc>,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize, sqlx::FromRow)]
struct FileEntry {
    id: Uuid,
    name: String,
    kind: String,
    size: i64,
    created_at: DateTime<Utc>,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize, sqlx::FromRow)]
struct DatasetEntry {
    id: Uuid,
    name: String,
    updated_at: DateTime<Utc>,
}

/// Viewers see only published reports.
pub async fn folder_contents(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Contents>> {
    need_folder(&app, &user, id, Access::View).await?;
    let viewer = user.role == Role::Viewer;
    let reports = "SELECT id, name, latest_version, published_version, updated_at FROM reports
        WHERE folder_id = $1 AND (published_version IS NOT NULL OR NOT $2) ORDER BY lower(name)";
    let files = "SELECT id, name, kind, size, created_at FROM files
        WHERE folder_id = $1 AND NOT $2 ORDER BY lower(name)";
    let datasets = "SELECT id, name, updated_at FROM shared_datasets
        WHERE folder_id = $1 AND NOT $2 ORDER BY lower(name)";
    Ok(Json(Contents {
        reports: sqlx::query_as(reports).bind(id).bind(viewer).fetch_all(&app.db).await?,
        files: sqlx::query_as(files).bind(id).bind(viewer).fetch_all(&app.db).await?,
        datasets: sqlx::query_as(datasets).bind(id).bind(viewer).fetch_all(&app.db).await?,
    }))
}

// Reports

/// Checks that the user has `needed` access to the folder holding something.
async fn need_in(
    app: &App,
    user: &User,
    folder_of: &'static str,
    id: Uuid,
    needed: Access,
) -> ApiResult<()> {
    let folder: Uuid = sqlx::query_scalar(folder_of).bind(id).fetch_one(&app.db).await?;
    need_folder(app, user, folder, needed).await
}

pub async fn need_report(app: &App, user: &User, id: Uuid, needed: Access) -> ApiResult<()> {
    need_in(app, user, "SELECT folder_id FROM reports WHERE id = $1", id, needed).await
}

pub async fn stored_report(app: &App, id: Uuid, version: i32) -> ApiResult<Report> {
    let Db(report) = sqlx::query_scalar(
        "SELECT definition FROM report_versions WHERE report_id = $1 AND version = $2",
    )
    .bind(id)
    .bind(version)
    .fetch_one(&app.db)
    .await?;
    Ok(report)
}

fn check_schema(report: &Report) -> ApiResult<()> {
    if report.schema_version != SCHEMA_VERSION {
        return Err(ApiError::Invalid("the report was made by another version of this app".into()));
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct NewReport {
    folder_id: Uuid,
    definition: Report,
}

pub async fn create_report(
    State(app): State<Arc<App>>,
    user: User,
    Json(form): Json<NewReport>,
) -> ApiResult<Json<Uuid>> {
    need_folder(&app, &user, form.folder_id, Access::Edit).await?;
    check_schema(&form.definition)?;
    check_report(&app, &user, &form.definition, None).await?;
    let mut tx = app.db.begin().await?;
    let id: Uuid =
        sqlx::query_scalar("INSERT INTO reports (folder_id, name) VALUES ($1, $2) RETURNING id")
            .bind(form.folder_id)
            .bind(name(&form.definition.name)?)
            .fetch_one(&mut *tx)
            .await?;
    add_version(&mut tx, id, 1, form.definition, &user).await?;
    tx.commit().await?;
    Ok(Json(id))
}

async fn add_version(
    tx: &mut sqlx::PgConnection,
    id: Uuid,
    version: i32,
    definition: Report,
    user: &User,
) -> ApiResult<()> {
    let sql = "INSERT INTO report_versions (report_id, version, definition, created_by)
               VALUES ($1, $2, $3, $4)";
    sqlx::query(sql).bind(id).bind(version).bind(Db(definition)).bind(user.id).execute(tx).await?;
    Ok(())
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize)]
pub struct Opened {
    id: Uuid,
    folder_id: Uuid,
    /// The version of `definition`.
    version: i32,
    latest_version: i32,
    published_version: Option<i32>,
    definition: Report,
}

#[derive(Deserialize)]
pub struct WhichVersion {
    version: Option<i32>,
}

/// Definitions contain SQL and scripts, so only people who may edit can read them.
pub async fn open_report(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
    Query(which): Query<WhichVersion>,
) -> ApiResult<Json<Opened>> {
    need_report(&app, &user, id, Access::Edit).await?;
    let sql = "SELECT folder_id, latest_version, published_version FROM reports WHERE id = $1";
    let (folder_id, latest_version, published_version): (Uuid, i32, Option<i32>) =
        sqlx::query_as(sql).bind(id).fetch_one(&app.db).await?;
    let version = which.version.unwrap_or(latest_version);
    let definition = stored_report(&app, id, version).await?;
    Ok(Json(Opened { id, folder_id, version, latest_version, published_version, definition }))
}

#[derive(Deserialize)]
pub struct SaveReport {
    /// The version the changes were made to.
    base_version: i32,
    definition: Report,
}

/// Saves a new version and returns its number.
pub async fn save_report(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
    Json(form): Json<SaveReport>,
) -> ApiResult<Json<i32>> {
    need_report(&app, &user, id, Access::Edit).await?;
    check_schema(&form.definition)?;
    let before = stored_report(&app, id, form.base_version).await?;
    check_report(&app, &user, &form.definition, Some(&before)).await?;
    let mut tx = app.db.begin().await?;
    // Matching the version makes sure `before` is what is being replaced.
    let sql =
        "UPDATE reports SET latest_version = latest_version + 1, name = $3, updated_at = now()
               WHERE id = $1 AND latest_version = $2 RETURNING latest_version";
    let version: i32 = sqlx::query_scalar(sql)
        .bind(id)
        .bind(form.base_version)
        .bind(name(&form.definition.name)?)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| ApiError::Conflict("someone else saved this report meanwhile".into()))?;
    add_version(&mut tx, id, version, form.definition, &user).await?;
    tx.commit().await?;
    Ok(Json(version))
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize, sqlx::FromRow)]
pub struct Version {
    version: i32,
    created_by: Option<String>,
    created_at: DateTime<Utc>,
}

pub async fn report_versions(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Vec<Version>>> {
    need_report(&app, &user, id, Access::Edit).await?;
    let sql = "SELECT version, u.display_name AS created_by, v.created_at
        FROM report_versions v LEFT JOIN users u ON u.id = v.created_by
        WHERE report_id = $1 ORDER BY version DESC";
    Ok(Json(sqlx::query_as(sql).bind(id).fetch_all(&app.db).await?))
}

#[derive(Deserialize)]
pub struct Publish {
    /// `null` withdraws the report.
    version: Option<i32>,
}

pub async fn publish_report(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
    Json(form): Json<Publish>,
) -> ApiResult<StatusCode> {
    need_report(&app, &user, id, Access::Edit).await?;
    if let Some(version) = form.version {
        let report = stored_report(&app, id, version).await?;
        let problems = reporter_engine::check(&report, &app.fonts);
        if !problems.is_empty() {
            return Err(ApiError::Problems(problems));
        }
    }
    sqlx::query("UPDATE reports SET published_version = $2 WHERE id = $1")
        .bind(id)
        .bind(form.version)
        .execute(&app.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_report(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    need_report(&app, &user, id, Access::Edit).await?;
    sqlx::query("DELETE FROM reports WHERE id = $1").bind(id).execute(&app.db).await?;
    Ok(StatusCode::NO_CONTENT)
}

// Shared datasets

const DATASET_FOLDER: &str = "SELECT folder_id FROM shared_datasets WHERE id = $1";

fn check_shared(dataset: &Dataset) -> ApiResult<()> {
    match dataset.source {
        None => Err(ApiError::Invalid("choose where the data comes from".into())),
        Some(Source::Shared { .. }) => {
            Err(ApiError::Invalid("a shared dataset cannot use another one".into()))
        }
        _ => Ok(()),
    }
}

#[derive(Deserialize)]
pub struct NewDataset {
    folder_id: Uuid,
    definition: Dataset,
}

pub async fn create_dataset(
    State(app): State<Arc<App>>,
    user: User,
    Json(form): Json<NewDataset>,
) -> ApiResult<Json<Uuid>> {
    need_folder(&app, &user, form.folder_id, Access::Edit).await?;
    check_shared(&form.definition)?;
    check_dataset(&app, &user, &form.definition, None).await?;
    let sql = "INSERT INTO shared_datasets (folder_id, name, definition)
               VALUES ($1, $2, $3) RETURNING id";
    let id = sqlx::query_scalar(sql)
        .bind(form.folder_id)
        .bind(name(&form.definition.name)?)
        .bind(Db(form.definition));
    Ok(Json(id.fetch_one(&app.db).await?))
}

pub async fn open_dataset(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Dataset>> {
    need_in(&app, &user, DATASET_FOLDER, id, Access::Edit).await?;
    let sql = "SELECT definition FROM shared_datasets WHERE id = $1";
    let Db(dataset) = sqlx::query_scalar(sql).bind(id).fetch_one(&app.db).await?;
    Ok(Json(dataset))
}

/// The report parameters a shared dataset expects, for those who may only use it.
pub async fn dataset_parameters(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Vec<String>>> {
    need_in(&app, &user, DATASET_FOLDER, id, Access::View).await?;
    let sql = "SELECT d.definition, c.settings FROM shared_datasets d
        LEFT JOIN connections c ON c.id::text = d.definition->'source'->>'connection'
        WHERE d.id = $1";
    let (Db(dataset), settings): (Db<Dataset>, Option<Db<Settings>>) =
        sqlx::query_as(sql).bind(id).fetch_one(&app.db).await?;
    Ok(Json(match &dataset.source {
        Some(Source::Query { sql, .. }) => {
            let dialect = settings.map_or(Dialect::Postgres, |Db(s)| s.dialect());
            reporter_data::query_parameters(sql, dialect)
        }
        Some(Source::Tables(query)) => query.parameters().into_iter().map(str::to_owned).collect(),
        _ => Vec::new(),
    }))
}

pub async fn save_dataset(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
    Json(definition): Json<Dataset>,
) -> ApiResult<StatusCode> {
    need_in(&app, &user, DATASET_FOLDER, id, Access::Edit).await?;
    check_shared(&definition)?;
    let sql = "SELECT definition FROM shared_datasets WHERE id = $1";
    let Db(before): Db<Dataset> = sqlx::query_scalar(sql).bind(id).fetch_one(&app.db).await?;
    check_dataset(&app, &user, &definition, Some(&before)).await?;
    // Matching the old definition makes sure the check above compared the right thing.
    let sql = "UPDATE shared_datasets SET name = $2, definition = $3, updated_at = now()
               WHERE id = $1 AND definition = $4";
    let done = sqlx::query(sql)
        .bind(id)
        .bind(name(&definition.name)?)
        .bind(Db(&definition))
        .bind(Db(&before))
        .execute(&app.db)
        .await?;
    if done.rows_affected() == 0 {
        return Err(ApiError::Conflict("someone else changed this dataset meanwhile".into()));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_dataset(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    need_in(&app, &user, DATASET_FOLDER, id, Access::Edit).await?;
    need_unused(&app, id).await?;
    sqlx::query("DELETE FROM shared_datasets WHERE id = $1").bind(id).execute(&app.db).await?;
    Ok(StatusCode::NO_CONTENT)
}

// Files

const FILE_FOLDER: &str = "SELECT folder_id FROM files WHERE id = $1";

/// Decides what a file is from its content where possible, and its name otherwise.
fn file_kind(name: &str, bytes: &Arc<Vec<u8>>) -> ApiResult<&'static str> {
    if bytes.starts_with(b"\x89PNG") || bytes.starts_with(&[0xff, 0xd8]) {
        ImageData::new(bytes.clone()).map_err(ApiError::Invalid)?;
        return Ok("image");
    }
    if bytes.starts_with(b"SQLite format 3\0") {
        return Ok("sqlite");
    }
    match FileKind::from_name(name) {
        Some(FileKind::Csv) => Ok("csv"),
        Some(FileKind::Xlsx) => Ok("xlsx"),
        Some(FileKind::Json) => Ok("json"),
        None => Err(ApiError::Invalid(
            "only CSV, Excel (.xlsx), JSON, SQLite, PNG and JPEG files are supported".into(),
        )),
    }
}

/// Expects a `folder_id` field followed by a `file`.
pub async fn upload(
    State(app): State<Arc<App>>,
    user: User,
    mut form: Multipart,
) -> ApiResult<Json<Uuid>> {
    let bad = |e: axum::extract::multipart::MultipartError| ApiError::Invalid(e.body_text());
    let mut folder = None;
    while let Some(field) = form.next_field().await.map_err(bad)? {
        match field.name() {
            Some("folder_id") => {
                let id = crate::access::parse_id(&field.text().await.map_err(bad)?)?;
                need_folder(&app, &user, id, Access::Edit).await?;
                folder = Some(id);
            }
            Some("file") => {
                let folder =
                    folder.ok_or_else(|| ApiError::Invalid("folder_id must come first".into()))?;
                let name = name(field.file_name().unwrap_or(""))?;
                let bytes = Arc::new(field.bytes().await.map_err(bad)?.to_vec());
                return store(&app, &user, folder, name, bytes).await.map(Json);
            }
            _ => {}
        }
    }
    Err(ApiError::Invalid("no file was sent".into()))
}

async fn store(
    app: &App,
    user: &User,
    folder: Uuid,
    name: String,
    bytes: Arc<Vec<u8>>,
) -> ApiResult<Uuid> {
    let (checked, content) = (name.clone(), bytes.clone());
    let kind = tokio::task::spawn_blocking(move || file_kind(&checked, &content))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))??;
    let mut tx = app.db.begin().await?;
    let sql = "INSERT INTO files (folder_id, name, kind, size, created_by)
               VALUES ($1, $2, $3, $4, $5) RETURNING id";
    let id: Uuid = sqlx::query_scalar(sql)
        .bind(folder)
        .bind(name)
        .bind(kind)
        .bind(bytes.len() as i64)
        .bind(user.id)
        .fetch_one(&mut *tx)
        .await?;
    // Written before the row becomes visible, so a listed file always has its content.
    tokio::fs::write(file_path(app, id), bytes.as_slice()).await?;
    tx.commit().await?;
    Ok(id)
}

pub async fn download_file(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    let (folder, name, kind): (Uuid, String, String) =
        sqlx::query_as("SELECT folder_id, name, kind FROM files WHERE id = $1")
            .bind(id)
            .fetch_one(&app.db)
            .await?;
    // Data files can hold more than a report shows, so viewers do not get them.
    if user.role == Role::Viewer || folder_access(&app, &user, folder).await? == Access::None {
        return Err(ApiError::NotFound);
    }
    let bytes = tokio::fs::read(file_path(&app, id)).await?;
    let content_type = match kind.as_str() {
        "image" => match ImageData::new(Arc::new(bytes.clone())) {
            Ok(image) if image.format == ImageFormat::Jpeg => "image/jpeg",
            _ => "image/png",
        },
        _ => "application/octet-stream",
    };
    Ok(attachment(bytes, content_type, &name, kind == "image"))
}

pub fn attachment(bytes: Vec<u8>, content_type: &str, name: &str, inline: bool) -> Response {
    let mut encoded = String::new();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(byte.into());
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    let how = if inline { "inline" } else { "attachment" };
    let headers: [(HeaderName, String); 3] = [
        (header::CONTENT_TYPE, content_type.to_owned()),
        (header::CONTENT_DISPOSITION, format!("{how}; filename*=UTF-8''{encoded}")),
        (header::CACHE_CONTROL, "private, no-cache".to_owned()),
    ];
    (headers, bytes).into_response()
}

pub async fn delete_file(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    need_in(&app, &user, FILE_FOLDER, id, Access::Edit).await?;
    need_unused(&app, id).await?;
    sqlx::query("DELETE FROM files WHERE id = $1").bind(id).execute(&app.db).await?;
    if let Err(e) = tokio::fs::remove_file(file_path(&app, id)).await {
        tracing::warn!("file {id} was left on disk: {e}");
    }
    Ok(StatusCode::NO_CONTENT)
}
