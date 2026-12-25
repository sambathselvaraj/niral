//! Reports from SQL Server Reporting Services.

use crate::App;
use crate::auth::{Role, User};
use crate::error::{ApiError, ApiResult};
use axum::Json;
use axum::extract::{Multipart, State};
use reporter_rdl::Imported;
use std::sync::Arc;

/// Converts a file and keeps nothing. The result is saved from the designer, like any other
/// report.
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
    let bad = |e: axum::extract::multipart::MultipartError| ApiError::Invalid(e.body_text());
    while let Some(field) = form.next_field().await.map_err(bad)? {
        if field.name() != Some("file") {
            continue;
        }
        let file_name = field.file_name().unwrap_or_default().to_owned();
        let name = file_name.rsplit_once('.').map_or(&*file_name, |(stem, _)| stem).trim();
        let name = if name.is_empty() { "Imported report" } else { name }.to_owned();
        let bytes = field.bytes().await.map_err(bad)?;
        let _place = app.workers.acquire().await;
        return tokio::task::spawn_blocking(move || reporter_rdl::import(&bytes, &name))
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?
            .map(Json)
            .map_err(|e| ApiError::Invalid(e.to_string()));
    }
    Err(ApiError::Invalid("no file was sent".into()))
}
