//! Reports from SQL Server Reporting Services.

use crate::App;
use crate::auth::{Role, User};
use crate::error::{ApiError, ApiResult};
use axum::Json;
use axum::extract::{Multipart, State};
use reporter_rdl::{Imported, SharedDataset};
use std::collections::HashMap;
use std::sync::Arc;

/// The ids of the reports with these names, in lower case. Left out are those that this person
/// cannot see, and names that several reports have.
async fn named(app: &App, user: &User, names: Vec<String>) -> ApiResult<HashMap<String, String>> {
    if names.is_empty() {
        return Ok(HashMap::new());
    }
    let names: Vec<_> = names.iter().map(|n| n.to_lowercase()).collect();
    let sql = "SELECT lower(name), min(id::text) FROM reports
        WHERE lower(name) = ANY($1) AND folder_access($2, folder_id) IS NOT NULL
        GROUP BY lower(name) HAVING count(*) = 1";
    let found: Vec<(String, String)> =
        sqlx::query_as(sql).bind(names).bind(user.id).fetch_all(&app.db).await?;
    Ok(found.into_iter().collect())
}

/// Converts a report, with the shared datasets that came along, and keeps nothing. The result is
/// saved from the designer, like any other report.
pub async fn import(
    State(app): State<Arc<App>>,
    user: User,
    mut form: Multipart,
) -> ApiResult<Json<Imported>> {
    if user.role == Role::Viewer {
        return Err(ApiError::Forbidden("viewers cannot design reports".into()));
    }
    // Practically every file has queries, which this user could not save.
    if !user.writes_code() {
        return Err(ApiError::Forbidden(
            "you may not add SQL, which reports from SSRS contain; ask someone who may".into(),
        ));
    }
    let mut report = None;
    let mut shared = Vec::new();
    let bad = |e: axum::extract::multipart::MultipartError| ApiError::Invalid(e.body_text());
    while let Some(field) = form.next_field().await.map_err(bad)? {
        if field.name() != Some("file") {
            continue;
        }
        let file_name = field.file_name().unwrap_or_default().to_owned();
        let (name, ending) = file_name.rsplit_once('.').unwrap_or((&file_name, ""));
        let (name, is_dataset) = (name.trim(), ending.eq_ignore_ascii_case("rsd"));
        let name = if name.is_empty() { "Imported report" } else { name }.to_owned();
        let file = field.bytes().await.map_err(bad)?;
        if is_dataset {
            shared.push(SharedDataset { name, file: file.into() });
        } else if report.replace((name, file)).is_some() {
            return Err(ApiError::Invalid(
                "choose one report at a time, and the shared datasets (.rsd) that it uses".into(),
            ));
        }
    }
    let Some((name, file)) = report else {
        return Err(ApiError::Invalid(
            "choose a report (.rdl). Shared datasets (.rsd) are imported together with the report \
             that uses them"
                .into(),
        ));
    };
    let reports = named(&app, &user, reporter_rdl::inner_reports(&file)).await?;
    let _place = app.workers.acquire().await;
    tokio::task::spawn_blocking(move || reporter_rdl::import_with(&file, &name, &shared, &reports))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map(Json)
        .map_err(|e| ApiError::Invalid(e.to_string()))
}
