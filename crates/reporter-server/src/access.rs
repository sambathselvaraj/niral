//! Who may do what: folders, and the parts of a report definition that need more trust.

use crate::App;
use crate::auth::User;
use crate::error::{ApiError, ApiResult};
use reporter_engine::Control;
use reporter_engine::model::{Dataset, Report, Source, TableQuery};
use serde::{Deserialize, Serialize};
use sqlx::types::Uuid;
use std::collections::HashSet;
use std::sync::Arc;

/// What someone may do in a folder. Each level includes the ones before it.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum Access {
    View,
    Edit,
    /// Also publishing, deleting reports and inviting others.
    Manage,
}

pub async fn folder_access(app: &App, user: &User, folder: Uuid) -> ApiResult<Option<Access>> {
    let sql = "SELECT folder_access($1, $2)";
    Ok(sqlx::query_scalar(sql).bind(user.id).bind(folder).fetch_one(&app.db).await?)
}

/// A folder the user cannot see is reported as missing.
pub async fn need_folder(app: &App, user: &User, folder: Uuid, needed: Access) -> ApiResult<()> {
    match folder_access(app, user, folder).await? {
        None => Err(ApiError::NotFound),
        Some(found) if found >= needed => Ok(()),
        Some(Access::Edit) => {
            Err(ApiError::Forbidden("only people who manage this folder can do this".into()))
        }
        Some(_) => Err(ApiError::Forbidden("you can look at this folder but not change it".into())),
    }
}

/// Tidies and checks a name typed by a person.
pub fn name(text: &str) -> ApiResult<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 200 || text.chars().any(char::is_control) {
        return Err(ApiError::Invalid("a name needs 1 to 200 ordinary characters".into()));
    }
    Ok(text.to_owned())
}

pub fn parse_id(text: &str) -> ApiResult<Uuid> {
    text.parse().map_err(|_| ApiError::Invalid(format!("\"{text}\" is not a valid id")))
}

/// The uploaded images an image source refers to. An expression may choose between several,
/// so every id written anywhere in it counts.
pub fn image_ids(source: &str) -> Vec<&str> {
    if source.starts_with("data:") {
        return Vec::new();
    }
    let parts = source.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'));
    parts.filter(|p| p.len() == 36 && p.parse::<Uuid>().is_ok()).collect()
}

/// What a definition contains that ordinary designers may not add.
#[derive(Default)]
struct Sensitive<'a> {
    code: HashSet<&'a str>,
    queries: HashSet<(&'a str, &'a str)>,
    /// Needs the connection, but no permission to write code.
    tables: Vec<&'a TableQuery>,
    files: HashSet<&'a str>,
    shared: HashSet<&'a str>,
    images: HashSet<&'a str>,
}

impl<'a> Sensitive<'a> {
    fn dataset(&mut self, dataset: &'a Dataset) {
        if let Some(code) = dataset.transform.as_deref().filter(|t| !t.trim().is_empty()) {
            self.code.insert(code);
        }
        match &dataset.source {
            Some(Source::Query { connection, sql }) => {
                self.queries.insert((connection, sql));
            }
            Some(Source::Tables(query)) => self.tables.push(query),
            Some(Source::File { id, .. }) => {
                self.files.insert(id);
            }
            Some(Source::Shared { id }) => {
                self.shared.insert(id);
            }
            Some(Source::Manual { .. }) | None => {}
        }
    }

    fn report(report: &'a Report) -> Self {
        let mut found = Sensitive::default();
        if !report.script.trim().is_empty() {
            found.code.insert(&report.script);
        }
        for dataset in &report.datasets {
            found.dataset(dataset);
        }
        found.images.extend(report.image_sources().into_iter().flat_map(image_ids));
        found
    }
}

/// Ends work that nobody waits for any more.
pub struct StopOnDrop(pub Arc<Control>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// Checks a definition before it is saved or previewed. Anything already in `before`, the
/// stored version, was approved when it was saved, so an ordinary designer can still edit
/// the layout of a report whose SQL someone else wrote.
pub async fn check_report(
    app: &App,
    user: &User,
    report: &Report,
    before: Option<&Report>,
) -> ApiResult<()> {
    let before = before.map(Sensitive::report).unwrap_or_default();
    check(app, user, Sensitive::report(report), before).await
}

pub async fn check_dataset(
    app: &App,
    user: &User,
    dataset: &Dataset,
    before: Option<&Dataset>,
) -> ApiResult<()> {
    let collect = |dataset| {
        let mut found = Sensitive::default();
        found.dataset(dataset);
        found
    };
    check(app, user, collect(dataset), before.map(collect).unwrap_or_default()).await
}

async fn check(app: &App, user: &User, now: Sensitive<'_>, before: Sensitive<'_>) -> ApiResult<()> {
    let new_code = now.code.difference(&before.code).next().is_some();
    let new_query = now.queries.difference(&before.queries).next().is_some();
    if (new_code || new_query) && !user.writes_code() {
        return Err(ApiError::Forbidden(
            "you may not add or change SQL or scripts; choose tables or use a shared dataset instead"
                .into(),
        ));
    }
    if user.is_admin() {
        return Ok(());
    }
    // Rewriting the SQL of an old connection needs access to that connection too.
    let written = now.queries.difference(&before.queries).map(|q| q.0);
    let chosen = now.tables.iter().filter(|q| !before.tables.contains(q));
    let connections: HashSet<&str> = written.chain(chosen.map(|q| q.connection.as_str())).collect();
    // A query without a connection cannot run, so it may be kept until one is chosen.
    for id in connections.into_iter().filter(|id| !id.is_empty()) {
        need_connection(app, user, parse_id(id)?).await?;
    }
    let files = now.files.difference(&before.files).chain(now.images.difference(&before.images));
    for id in files {
        need_item(app, user, "SELECT folder_id FROM files WHERE id = $1", parse_id(id)?).await?;
    }
    for id in now.shared.difference(&before.shared) {
        let sql = "SELECT folder_id FROM shared_datasets WHERE id = $1";
        need_item(app, user, sql, parse_id(id)?).await?;
    }
    Ok(())
}

/// Designing with a connection, which includes seeing everything its login can read.
pub async fn need_connection(app: &App, user: &User, id: Uuid) -> ApiResult<()> {
    let sql = "SELECT can_use_connection($1, $2)";
    if sqlx::query_scalar(sql).bind(user.id).bind(id).fetch_one(&app.db).await? {
        return Ok(());
    }
    Err(ApiError::Forbidden("you may not use one of the connections".into()))
}

async fn need_item(app: &App, user: &User, sql: &'static str, id: Uuid) -> ApiResult<()> {
    let folder: Option<Uuid> = sqlx::query_scalar(sql).bind(id).fetch_optional(&app.db).await?;
    let missing = || ApiError::Invalid("the report uses a file or dataset you cannot see".into());
    let access = folder_access(app, user, folder.ok_or_else(missing)?).await?;
    if access.is_none() { Err(missing()) } else { Ok(()) }
}
