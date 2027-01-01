//! Who may do what: folders, and the parts of a report definition that need more trust.

use crate::App;
use crate::auth::{Role, User};
use crate::error::{ApiError, ApiResult};
use crate::shelf;
use chrono::Utc;
use reporter_engine::model::{Dataset, Report, Source, TableQuery};
use reporter_engine::{Control, RenderError};
use serde::{Deserialize, Serialize};
use sqlx::types::Uuid;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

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

/// The uploaded images among the ids in a design script. It can use every image whose id is
/// written in it, but none that it puts together while it runs. Any other id is just a value.
pub async fn scripted_images<'a>(app: &App, ids: Vec<&'a str>) -> ApiResult<Vec<&'a str>> {
    let parsed: Vec<Uuid> = ids.iter().filter_map(|id| id.parse().ok()).collect();
    if parsed.is_empty() {
        return Ok(Vec::new());
    }
    let sql = "SELECT id FROM files WHERE id = ANY($1) AND kind = 'image'";
    let images: Vec<Uuid> = sqlx::query_scalar(sql).bind(parsed).fetch_all(&app.db).await?;
    Ok(ids.into_iter().filter(|id| id.parse().is_ok_and(|id| images.contains(&id))).collect())
}

/// The reports among the ids in a design script, like its images.
async fn scripted_reports(app: &App, ids: &[&str]) -> ApiResult<Vec<Uuid>> {
    let parsed: Vec<Uuid> = ids.iter().filter_map(|id| id.parse().ok()).collect();
    if parsed.is_empty() {
        return Ok(Vec::new());
    }
    let sql = "SELECT id FROM reports WHERE id = ANY($1)";
    Ok(sqlx::query_scalar(sql).bind(parsed).fetch_all(&app.db).await?)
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
    reports: HashSet<&'a str>,
    /// Every id in the design script, whatever it is for.
    mentioned: HashSet<&'a str>,
}

impl<'a> Sensitive<'a> {
    fn dataset(&mut self, dataset: &'a Dataset) {
        if let Some(code) = script_of(dataset) {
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
        found.code.extend(report.design.as_deref());
        for dataset in &report.datasets {
            found.dataset(dataset);
        }
        found.images.extend(report.image_sources().into_iter().flat_map(image_ids));
        found.reports.extend(report.subreports().iter().map(|s| s.report.as_str()));
        found.mentioned.extend(report.design.iter().flat_map(|design| image_ids(design)));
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

/// How long the top level of a design script may take. It only declares things.
const DECLARE: Duration = Duration::from_secs(10);

/// Runs the top level of a design script. What it declares takes the place of whatever the
/// browser sent along, so that the checks see what will really be used.
pub async fn declared(app: &App, design: String, name: String) -> ApiResult<Report> {
    let permit = tokio::time::timeout(app.config.run_timeout, app.workers.clone().acquire_owned())
        .await
        .map_err(|_| ApiError::TooMany("the server is busy; try again shortly".into()))?
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let timeout = DECLARE.min(app.config.run_timeout);
    let control = Arc::new(Control::with_deadline(Instant::now() + timeout));
    // Nobody waits for the answer any more once the browser has asked again.
    let _stop = StopOnDrop(control.clone());
    let run = move || {
        let _permit = permit;
        reporter_engine::declare(&design, &name, Utc::now(), &control)
    };
    let made = tokio::task::spawn_blocking(run).await;
    made.map_err(|e| ApiError::Internal(e.to_string()))?.map_err(|e| match e {
        RenderError::Stopped(_) => {
            ApiError::Invalid("the design script takes too long outside of its functions".into())
        }
        other => other.into(),
    })
}

/// Makes a definition from a browser ready to be saved or run, or refuses it. `before` is the
/// stored version.
pub async fn prepare(
    app: &App,
    user: &User,
    mut report: Report,
    before: Option<&Report>,
) -> ApiResult<Report> {
    if let Some(design) = report.design.take() {
        // Not even its top level runs before it is allowed.
        let approved = before.is_some_and(|b| b.design.as_ref() == Some(&design));
        if !approved && !user.writes_code() {
            return Err(ApiError::Forbidden("you may not add or change scripts".into()));
        }
        report = declared(app, design, report.name).await?;
    }
    check_report(app, user, &report, before).await?;
    report.trusted = trusted(app, user, &report, before).await?;
    Ok(report)
}

/// The reports inside this one whose hidden parameters it may set: those that this person can
/// change, and those that were approved before, as long as the same values go to them.
async fn trusted(
    app: &App,
    user: &User,
    report: &Report,
    before: Option<&Report>,
) -> ApiResult<Vec<String>> {
    let shown = shelf::mentioned(report);
    if shown.is_empty() {
        return Ok(Vec::new());
    }
    let mut trusted: HashSet<Uuid> = HashSet::new();
    if user.role != Role::Viewer {
        let sql = "SELECT id FROM reports
            WHERE id = ANY($1) AND folder_access($2, folder_id) IN ('edit', 'manage')";
        let own: Vec<Uuid> =
            sqlx::query_scalar(sql).bind(&shown).bind(user.id).fetch_all(&app.db).await?;
        trusted.extend(own);
    }
    if let Some(before) = before.filter(|b| decides(b) == decides(report)) {
        let kept = before.trusted.iter().filter_map(|id| id.parse().ok());
        trusted.extend(kept.filter(|id| shown.contains(id)));
    }
    for s in report.subreports() {
        let Ok(id) = s.report.parse::<Uuid>() else { continue };
        if trusted.contains(&id) {
            continue;
        }
        let sql = "SELECT p->>'name' FROM reports r
            JOIN report_versions v ON v.report_id = r.id AND v.version = r.published_version,
            jsonb_array_elements(v.definition->'parameters') p
            WHERE r.id = $1 AND (p->>'hidden')::boolean";
        let hidden: Vec<String> = sqlx::query_scalar(sql).bind(id).fetch_all(&app.db).await?;
        let set = |name: &&String| s.parameters.keys().any(|k| k.eq_ignore_ascii_case(name));
        if let Some(name) = hidden.iter().find(set) {
            return Err(ApiError::Forbidden(format!(
                "\"{name}\" is a hidden parameter of another report. Only somebody who can change \
                 that report may set it, or change what goes to it"
            )));
        }
    }
    let mut trusted: Vec<_> = trusted.iter().map(Uuid::to_string).collect();
    trusted.sort();
    Ok(trusted)
}

/// Everything in a report that has a say in the values for the reports inside it.
fn decides(report: &Report) -> serde_json::Value {
    let mut shows: Vec<_> = [&report.page_header, &report.body, &report.page_footer]
        .into_iter()
        .flat_map(|section| section.items.iter().cloned())
        .filter(|item| item.shows_reports())
        .collect();
    for item in &mut shows {
        // Moving it changes nothing about them.
        (item.x, item.y) = Default::default();
    }
    shows.sort_by(|a, b| a.name.cmp(&b.name));
    let mut decides = serde_json::json!({
        "items": shows,
        "datasets": report.datasets,
        "parameters": report.parameters,
        "locale": report.locale,
        "script": report.script,
        "design": report.design,
    });
    // Expressions can use the name too, but seldom do. Otherwise anybody may change it.
    if decides.to_string().contains("report_name") {
        decides["name"] = report.name.as_str().into();
    }
    decides
}

/// Checks a definition before it is saved or previewed. Anything already in `before`, the
/// stored version, was approved when it was saved, so an ordinary designer can still edit
/// the layout of a report whose SQL someone else wrote.
async fn check_report(
    app: &App,
    user: &User,
    report: &Report,
    before: Option<&Report>,
) -> ApiResult<()> {
    if let Some(before) = before
        && !user.writes_code()
        && report.datasets.iter().any(|d| unprotected(d, &before.datasets))
    {
        return Err(script_kept());
    }
    let before = before.map(Sensitive::report).unwrap_or_default();
    check(app, user, Sensitive::report(report), before).await
}

fn script_of(dataset: &Dataset) -> Option<&str> {
    dataset.transform.as_deref().filter(|t| !t.trim().is_empty())
}

/// Whether a dataset lost the script it had. The script may be what shows people only their own
/// rows, so taking it away needs the same permission as writing it.
fn unprotected(dataset: &Dataset, before: &[Dataset]) -> bool {
    let same_script = |b: &Dataset| script_of(b) == script_of(dataset);
    let known = before.iter().any(|b| b.source == dataset.source && same_script(b));
    // Another name does not make it another dataset.
    let was = |b: &&Dataset| b.name == dataset.name || b.source == dataset.source;
    !known && before.iter().filter(was).any(|b| script_of(b).is_some() && !same_script(b))
}

fn script_kept() -> ApiError {
    ApiError::Forbidden(
        "you may not remove or change the script of a dataset, because it can decide who sees \
         which rows"
            .into(),
    )
}

pub async fn check_dataset(
    app: &App,
    user: &User,
    dataset: &Dataset,
    before: Option<&Dataset>,
) -> ApiResult<()> {
    let had = before.and_then(script_of);
    if had.is_some() && had != script_of(dataset) && !user.writes_code() {
        return Err(script_kept());
    }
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
    let mentioned: Vec<&str> = now.mentioned.difference(&before.mentioned).copied().collect();
    let scripted = scripted_images(app, mentioned.clone()).await?;
    let files = now.files.difference(&before.files).chain(now.images.difference(&before.images));
    for id in files.chain(&scripted) {
        need_item(app, user, "SELECT folder_id FROM files WHERE id = $1", parse_id(id)?).await?;
    }
    let mut reports = scripted_reports(app, &mentioned).await?;
    for id in now.reports.difference(&before.reports).filter(|id| !id.is_empty()) {
        reports.push(parse_id(id)?);
    }
    for id in reports {
        need_item(app, user, "SELECT folder_id FROM reports WHERE id = $1", id).await?;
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
    let missing =
        || ApiError::Invalid("the report uses a file, dataset or report you cannot see".into());
    let access = folder_access(app, user, folder.ok_or_else(missing)?).await?;
    if access.is_none() { Err(missing()) } else { Ok(()) }
}
