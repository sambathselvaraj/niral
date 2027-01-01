//! Running reports: the queue, its results, and previews from the designer.

use crate::App;
use crate::access::{Access, StopOnDrop, declared, prepare};
use crate::ai::access::need_designer;
use crate::auth::{Role, User};
use crate::content::{attachment, need_report, stored_report};
use crate::error::{ApiError, ApiResult};
use crate::load::{Loader, Prompt, Supplied};
use crate::shelf::Shelf;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use reporter_engine::model::{DataType, Report};
use reporter_engine::{Control, Input, OutputFormat, Person, Problem, RenderError, Warning};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::types::{Json as Db, Uuid};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, OwnedSemaphorePermit};
use tokio::task::JoinHandle;

const MAX_PER_USER: usize = 5;
/// One for the pages and one for each other format.
const MAX_PER_LINK: usize = 3;
/// The visitors of websites together. More would only wait, and keep people here waiting too.
const MAX_VISITORS: usize = 100;

/// Shown instead of what only the log should say.
pub const SERVER_FAULT: &str = "something went wrong on the server";

/// Who may only have a few runs at once.
#[derive(Clone, Copy, PartialEq)]
enum Limited {
    Person(Uuid),
    Link(Uuid),
}

/// Runs that are waiting or working, so that they can be cancelled. Those of a schedule
/// belong to nobody here, because they do not count towards what a person may start.
#[derive(Default)]
pub struct Active(Mutex<HashMap<Uuid, Underway>>);

struct Underway {
    by: Option<Limited>,
    cancel: Arc<Notify>,
}

impl Active {
    fn add(&self, run: Uuid, by: Option<Limited>) -> Arc<Notify> {
        let notify = Arc::new(Notify::new());
        let mut runs = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        runs.insert(run, Underway { by, cancel: notify.clone() });
        notify
    }

    fn remove(&self, run: Uuid) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).remove(&run);
    }

    pub fn cancel(&self, run: Uuid) {
        if let Some(run) = self.0.lock().unwrap_or_else(PoisonError::into_inner).get(&run) {
            // Remembered if the run is not listening yet.
            run.cancel.notify_one();
        }
    }

    fn count(&self, which: impl Fn(Limited) -> bool) -> usize {
        let runs = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        runs.values().filter(|r| r.by.is_some_and(&which)).count()
    }
}

pub fn output_path(app: &App, run: Uuid, format: OutputFormat) -> PathBuf {
    app.config.data_dir.join("output").join(format!("{run}.{}", format.name()))
}

/// What to run, and into what kind of file.
pub struct Order {
    pub report: Report,
    pub params: Supplied,
    pub format: OutputFormat,
    /// The API key that asked for it, if one did.
    pub key: Option<Uuid>,
    /// The link of the visitor who asked for it, if one did.
    pub link: Option<ForLink>,
}

#[derive(Clone, Copy)]
pub struct ForLink {
    pub id: Uuid,
    /// Nobody can get the file after that.
    pub until: DateTime<Utc>,
}

struct Output {
    bytes: Vec<u8>,
    /// Spreadsheets have none.
    pages: Option<i32>,
    warnings: Vec<Warning>,
}

/// A run that is in the database but not started.
struct Recorded {
    id: Uuid,
    order: Order,
    user: Person,
    cancelled: Arc<Notify>,
}

/// `by` is whose few runs at once it uses up, if anybody's.
async fn record(
    app: &App,
    user: &User,
    report_id: Option<Uuid>,
    order: Order,
    by: Option<Limited>,
) -> ApiResult<Recorded> {
    let sql = "INSERT INTO runs (user_id, report_id, name, expires_at, format, key_id, link_id)
        VALUES ($1, $2, $3, LEAST(now() + make_interval(secs => $4), $8), $5, $6, $7)
        RETURNING id";
    let person = user.person(app).await?;
    let id: Uuid = sqlx::query_scalar(sql)
        .bind(user.id)
        .bind(report_id)
        .bind(&order.report.name)
        .bind(app.config.keep_output.as_secs_f64())
        .bind(order.format.name())
        .bind(order.key)
        .bind(order.link.map(|l| l.id))
        .bind(order.link.map(|l| l.until))
        .fetch_one(&app.db)
        .await?;
    let cancelled = app.active.add(id, by);
    Ok(Recorded { id, order, user: person, cancelled })
}

async fn perform(app: Arc<App>, run: Recorded) {
    let Recorded { id, order, user, cancelled } = run;
    let format = order.format;
    // A task of its own, so that even a panic ends with the run marked as failed.
    let work = tokio::spawn(work(app.clone(), id, order, user, cancelled));
    let result =
        work.await.unwrap_or_else(|e| Err(ApiError::Internal(format!("run {id} stopped: {e}"))));
    if let Err(e) = finish(&app, id, format, result).await {
        tracing::error!("the result of run {id} was not recorded: {e}");
    }
    app.active.remove(id);
}

/// Records a run and starts it in the background. It goes on whether or not anybody waits for its
/// end.
pub async fn start(
    app: Arc<App>,
    user: &User,
    report_id: Option<Uuid>,
    order: Order,
) -> ApiResult<(Uuid, JoinHandle<()>)> {
    let (by, most) = match order.link {
        Some(link) => (Limited::Link(link.id), MAX_PER_LINK),
        None => (Limited::Person(user.id), MAX_PER_USER),
    };
    if app.active.count(|other| other == by) >= most {
        return Err(ApiError::TooMany("wait for your other reports to finish".into()));
    }
    if order.link.is_some()
        && app.active.count(|other| matches!(other, Limited::Link(_))) >= MAX_VISITORS
    {
        return Err(ApiError::TooMany(
            "many people are looking at reports; try again in a minute".into(),
        ));
    }
    let run = record(&app, user, report_id, order, Some(by)).await?;
    let id = run.id;
    Ok((id, tokio::spawn(perform(app, run))))
}

/// Runs a report for a schedule and waits for its file. The inner error is one for the owner.
pub async fn scheduled(
    app: &Arc<App>,
    owner: &User,
    report_id: Uuid,
    report: Report,
    params: Supplied,
    format: OutputFormat,
) -> ApiResult<Result<PathBuf, String>> {
    let order = Order { report, params, format, key: None, link: None };
    // Several schedules are often due together. The workers take them one after another.
    let run = record(app, owner, Some(report_id), order, None).await?;
    let id = run.id;
    perform(app.clone(), run).await;
    let run = own(app, owner, id).await?;
    if run.status == "done" {
        return Ok(Ok(output_path(app, id, format)));
    }
    let problems = run.problems.0.as_array().into_iter().flatten().map(|p| {
        let part = |name: &str| p[name].as_str().unwrap_or_default().to_owned();
        format!("{}: {}", part("component"), part("message"))
    });
    let first = run.error.unwrap_or_else(|| "the run was stopped".into());
    Ok(Err(std::iter::once(first).chain(problems).collect::<Vec<_>>().join("\n")))
}

/// Makes a file while the caller waits, however busy the server is. It is not one of the
/// person's runs, because a schedule can make hundreds of them.
pub async fn unrecorded(
    app: &Arc<App>,
    user: &User,
    report: Report,
    params: Supplied,
    format: OutputFormat,
) -> ApiResult<Vec<u8>> {
    let loader = patient_loader(app.clone(), user, report).await?;
    let _stop = StopOnDrop(loader.control.clone());
    let made = tokio::time::timeout(app.config.run_timeout, produce(loader, params, format)).await;
    Ok(made.map_err(|_| ApiError::Invalid("the report took too long".into()))??.bytes)
}

/// `None` means the run was cancelled.
async fn work(
    app: Arc<App>,
    id: Uuid,
    order: Order,
    user: Person,
    cancelled: Arc<Notify>,
) -> ApiResult<Option<Output>> {
    let Order { report, params, format, .. } = order;
    let report = Arc::new(report);
    let permit = tokio::select! {
        () = cancelled.notified() => return Ok(None),
        permit = app.workers.clone().acquire_owned() => {
            Arc::new(permit.map_err(|e| ApiError::Internal(e.to_string()))?)
        }
    };
    sqlx::query("UPDATE runs SET status = 'running' WHERE id = $1")
        .bind(id)
        .execute(&app.db)
        .await?;
    let timeout = app.config.run_timeout;
    let control = Arc::new(Control::with_deadline(Instant::now() + timeout));
    let loader = Loader {
        app,
        report,
        user,
        run_at: Utc::now(),
        control: control.clone(),
        permit,
        scripts: true,
    };
    tokio::select! {
        () = cancelled.notified() => {
            control.cancel();
            Ok(None)
        }
        result = tokio::time::timeout(timeout, produce(loader, params, format)) => {
            // Blocking work notices the same deadline by itself.
            result.map_err(|_| ApiError::Invalid("the report took too long".into()))?.map(Some)
        }
    }
}

async fn produce(loader: Loader, params: Supplied, format: OutputFormat) -> ApiResult<Output> {
    let params = loader.resolve(params).await?;
    let data = loader.load_all(&params).await?;
    let assets = loader.images().await?;
    let (app, report) = (loader.app.clone(), loader.report.clone());
    let (user, run_at, control) = (loader.user.clone(), loader.run_at, loader.control.clone());
    let library = Some(Shelf::of(&loader));
    let output = loader
        .blocking(move || {
            let input =
                Input { data, params, assets, fonts: &app.fonts, user, run_at, control, library };
            let as_csv = match format {
                OutputFormat::Pdf => {
                    return reporter_engine::render(&report, input).map(|r| Output {
                        bytes: r.pdf,
                        pages: Some(r.pages as i32),
                        warnings: r.warnings,
                    });
                }
                OutputFormat::Xlsx => false,
                OutputFormat::Csv => true,
            };
            reporter_engine::export(&report, input, as_csv).map(|e| Output {
                bytes: e.bytes,
                pages: None,
                warnings: e.warnings,
            })
        })
        .await??;
    Ok(output)
}

async fn finish(
    app: &App,
    id: Uuid,
    format: OutputFormat,
    result: ApiResult<Option<Output>>,
) -> ApiResult<()> {
    let result = match result {
        Ok(Some(output)) => {
            match tokio::fs::write(output_path(app, id, format), &output.bytes).await {
                Ok(()) => Ok(Some(output)),
                Err(e) => Err(e.into()),
            }
        }
        other => other,
    };
    let (status, error, problems, warnings, pages) = match result {
        Ok(Some(r)) => ("done", None, Vec::new(), r.warnings, r.pages),
        Ok(None) => ("cancelled", None, Vec::new(), Vec::new(), None),
        Err(ApiError::Problems(problems)) => {
            ("failed", Some("the report has problems".to_owned()), problems, Vec::new(), None)
        }
        Err(ApiError::Internal(message)) => {
            tracing::error!("run {id}: {message}");
            ("failed", Some(SERVER_FAULT.to_owned()), Vec::new(), Vec::new(), None)
        }
        Err(e) => ("failed", Some(e.to_string()), Vec::new(), Vec::new(), None),
    };
    let sql = "UPDATE runs SET status = $2, error = $3, problems = $4, warnings = $5, pages = $6,
               finished_at = now(),
               -- A visitor may complain later than the file would have been kept.
               expires_at = CASE WHEN $2 = 'failed' THEN now() + make_interval(secs => $7)
                   ELSE expires_at END
               WHERE id = $1";
    sqlx::query(sql)
        .bind(id)
        .bind(status)
        .bind(error)
        .bind(Db(problems))
        .bind(Db(warnings))
        .bind(pages)
        .bind(app.config.keep_output.as_secs_f64())
        .execute(&app.db)
        .await?;
    Ok(())
}

#[derive(Deserialize)]
pub struct RunForm {
    #[serde(default)]
    pub params: Supplied,
    #[serde(default)]
    pub format: OutputFormat,
}

pub async fn published(app: &App, user: &User, id: Uuid) -> ApiResult<Report> {
    need_report(app, user, id, Access::View).await?;
    let version: Option<i32> =
        sqlx::query_scalar("SELECT published_version FROM reports WHERE id = $1")
            .bind(id)
            .fetch_one(&app.db)
            .await?;
    stored_report(app, id, version.ok_or(ApiError::NotFound)?).await
}

/// Whether somebody sees the hidden parameters of a report and may give them a value.
pub async fn sees_hidden(app: &App, user: &User, report: Uuid) -> ApiResult<bool> {
    if user.role == Role::Viewer {
        return Ok(false);
    }
    let sql = "SELECT folder_access($1, folder_id) FROM reports WHERE id = $2";
    let access: Option<Access> =
        sqlx::query_scalar(sql).bind(user.id).bind(report).fetch_one(&app.db).await?;
    Ok(access.is_some_and(|a| a >= Access::Edit))
}

/// Refuses values for hidden parameters from people who only run the report, because those can
/// decide which rows they see.
pub async fn check_hidden(
    app: &App,
    user: &User,
    id: Uuid,
    report: &Report,
    params: &Supplied,
) -> ApiResult<()> {
    let set = |name: &String| params.get(name).is_some_and(|v| !reporter_engine::is_blank(v));
    let hidden: Vec<_> = report.parameters.iter().filter(|p| p.hidden && set(&p.name)).collect();
    if hidden.is_empty() || sees_hidden(app, user, id).await? {
        return Ok(());
    }
    let problem = |name: &String| Problem {
        component: name.clone(),
        message: "only people who can change the report can set this".into(),
        line: 0,
        column: 0,
    };
    Err(ApiError::Problems(hidden.iter().map(|p| problem(&p.name)).collect()))
}

/// What to ask somebody who runs the published version.
pub async fn prompts(
    app: Arc<App>,
    user: &User,
    id: Uuid,
    given: Supplied,
) -> ApiResult<Json<Vec<Prompt>>> {
    let report = published(&app, user, id).await?;
    check_hidden(&app, user, id, &report, &given).await?;
    let all = sees_hidden(&app, user, id).await?;
    let prompts = loader(app, user, report).await?.prompts(given).await?;
    Ok(Json(Prompt::only(prompts, |p| all || !p.is_hidden())))
}

/// Runs the published version.
pub async fn run_report(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
    Json(form): Json<RunForm>,
) -> ApiResult<Json<Uuid>> {
    let report = published(&app, &user, id).await?;
    check_hidden(&app, &user, id, &report, &form.params).await?;
    let order = Order { report, params: form.params, format: form.format, key: None, link: None };
    start(app, &user, Some(id), order).await.map(|(run, _)| Json(run))
}

/// Loads something small while the caller waits.
pub async fn loader(app: Arc<App>, user: &User, report: Report) -> ApiResult<Loader> {
    let timeout = app.config.run_timeout;
    let permit = tokio::time::timeout(timeout, app.workers.clone().acquire_owned())
        .await
        .map_err(|_| ApiError::TooMany("the server is busy; try again shortly".into()))?
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    loader_with(app, user, report, permit).await
}

/// Like `loader`, but waits its turn however long that takes, because nobody is watching.
pub async fn patient_loader(app: Arc<App>, user: &User, report: Report) -> ApiResult<Loader> {
    let permit = app.workers.clone().acquire_owned().await;
    let permit = permit.map_err(|e| ApiError::Internal(e.to_string()))?;
    loader_with(app, user, report, permit).await
}

async fn loader_with(
    app: Arc<App>,
    user: &User,
    report: Report,
    permit: OwnedSemaphorePermit,
) -> ApiResult<Loader> {
    let person = user.person(&app).await?;
    let timeout = app.config.run_timeout;
    Ok(Loader {
        app,
        report: Arc::new(report),
        user: person,
        run_at: Utc::now(),
        control: Arc::new(Control::with_deadline(Instant::now() + timeout)),
        permit: Arc::new(permit),
        scripts: true,
    })
}

pub async fn report_prompts(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Vec<Prompt>>> {
    prompts(app, &user, id, Supplied::new()).await
}

#[derive(Deserialize)]
pub struct Entered {
    #[serde(default)]
    pub params: Supplied,
}

/// The same again after something was entered that choices depend on.
pub async fn report_prompts_for(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
    Json(form): Json<Entered>,
) -> ApiResult<Json<Vec<Prompt>>> {
    prompts(app, &user, id, form.params).await
}

/// Nobody should wait long for pages without data.
const OUTLINE_TIME: Duration = Duration::from_secs(3);

/// What to make of a report and its data.
type Work<T> = fn(&Report, Input) -> Result<T, RenderError>;

/// Runs a report without its data, for its pages with the names of fields instead. It is not one
/// of the person's runs.
pub async fn without_data<T: Send + 'static>(
    app: Arc<App>,
    user: &User,
    report: Report,
    work: Work<T>,
) -> ApiResult<T> {
    let mut loader = loader(app, user, report).await?;
    let time = OUTLINE_TIME.min(loader.app.config.run_timeout);
    loader.control = Arc::new(Control::with_deadline(Instant::now() + time));
    let _stop = StopOnDrop(loader.control.clone());
    let params = loader.defaults().await?;
    let assets = loader.images().await?;
    let (app, report) = (loader.app.clone(), loader.report.clone());
    let (user, run_at, control) = (loader.user.clone(), loader.run_at, loader.control.clone());
    // A box stands in for each.
    let library = None;
    let work = move || {
        let data = HashMap::new();
        let input =
            Input { data, params, assets, fonts: &app.fonts, user, run_at, control, library };
        work(&report, input)
    };
    Ok(loader.blocking(work).await??)
}

/// Runs a report with its data while the caller waits.
pub async fn with_data<T: Send + 'static>(
    app: Arc<App>,
    user: &User,
    report: Report,
    params: Supplied,
    work: Work<T>,
) -> ApiResult<T> {
    let timeout = app.config.run_timeout;
    let loader = loader(app, user, report).await?;
    let _stop = StopOnDrop(loader.control.clone());
    tokio::time::timeout(timeout, async {
        let params = loader.resolve(params).await?;
        let data = loader.load_all(&params).await?;
        let assets = loader.images().await?;
        let (app, report) = (loader.app.clone(), loader.report.clone());
        let (user, run_at, control) = (loader.user.clone(), loader.run_at, loader.control.clone());
        let library = Some(Shelf::of(&loader));
        let work = move || {
            let input =
                Input { data, params, assets, fonts: &app.fonts, user, run_at, control, library };
            work(&report, input)
        };
        Ok(loader.blocking(work).await??)
    })
    .await
    .map_err(|_| ApiError::Invalid("the report took too long".into()))?
}

async fn outline(app: Arc<App>, user: &User, report: Report) -> ApiResult<Response> {
    let name = format!("{}.pdf", report.name);
    let made = without_data(app, user, report, reporter_engine::outline).await?;
    Ok(attachment(made.pdf, OutputFormat::Pdf.content_type(), &name, true))
}

pub async fn report_outline(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    let report = published(&app, &user, id).await?;
    outline(app, &user, report).await
}

/// An unsaved definition from the designer.
#[derive(Deserialize)]
pub struct Draft {
    /// The saved report being edited, if any.
    report_id: Option<Uuid>,
    definition: Report,
    #[serde(default)]
    params: Supplied,
    #[serde(default)]
    format: OutputFormat,
}

async fn check_draft(app: &App, user: &User, mut draft: Draft) -> ApiResult<Draft> {
    draft.definition = approved(app, user, draft.report_id, draft.definition).await?;
    Ok(draft)
}

/// A draft is held to the same rules as a save. Otherwise previewing would be a way to run
/// SQL that could not be saved.
pub async fn approved(
    app: &App,
    user: &User,
    report_id: Option<Uuid>,
    definition: Report,
) -> ApiResult<Report> {
    need_designer(user)?;
    let before = match report_id {
        Some(id) => {
            need_report(app, user, id, Access::Edit).await?;
            let latest = sqlx::query_scalar("SELECT latest_version FROM reports WHERE id = $1");
            let latest = latest.bind(id).fetch_one(&app.db).await?;
            Some(stored_report(app, id, latest).await?)
        }
        None => None,
    };
    prepare(app, user, definition, before.as_ref()).await
}

pub async fn preview(
    State(app): State<Arc<App>>,
    user: User,
    Json(draft): Json<Draft>,
) -> ApiResult<Json<Uuid>> {
    let draft = check_draft(&app, &user, draft).await?;
    let Draft { definition: report, params, format, report_id, .. } = draft;
    let order = Order { report, params, format, key: None, link: None };
    start(app, &user, report_id, order).await.map(|(run, _)| Json(run))
}

pub async fn preview_prompts(
    State(app): State<Arc<App>>,
    user: User,
    Json(draft): Json<Draft>,
) -> ApiResult<Json<Vec<Prompt>>> {
    let draft = check_draft(&app, &user, draft).await?;
    loader(app, &user, draft.definition).await?.prompts(draft.params).await.map(Json)
}

pub async fn preview_outline(
    State(app): State<Arc<App>>,
    user: User,
    Json(draft): Json<Draft>,
) -> ApiResult<Response> {
    let draft = check_draft(&app, &user, draft).await?;
    outline(app, &user, draft.definition).await
}

/// Looks at a definition without running it. Only a few at once, because a large one takes a
/// while, and it goes on when the browser has left.
pub async fn examine<T: Send + 'static>(
    app: &App,
    work: impl FnOnce() -> T + Send + 'static,
) -> ApiResult<T> {
    let permit = app.checking.clone().acquire_owned().await;
    let permit = permit.map_err(|e| ApiError::Internal(e.to_string()))?;
    let work = move || {
        let _permit = permit;
        work()
    };
    tokio::task::spawn_blocking(work).await.map_err(|e| ApiError::Internal(e.to_string()))
}

/// Finds mistakes in expressions and layout. Only for people who may write code does this run
/// the top level of a design script, so nobody needs a permission.
pub async fn check(
    State(app): State<Arc<App>>,
    user: User,
    Json(mut report): Json<Report>,
) -> ApiResult<Json<Vec<Problem>>> {
    need_designer(&user)?;
    if user.writes_code()
        && let Some(design) = report.design.take()
    {
        report = match declared(&app, design, report.name).await {
            Err(ApiError::Problems(problems)) => return Ok(Json(problems)),
            other => other?,
        };
    }
    let shared = app.clone();
    examine(&app, move || reporter_engine::check(&report, &shared.fonts)).await.map(Json)
}

/// The script that makes the same report as a definition.
pub async fn script(
    State(app): State<Arc<App>>,
    user: User,
    Json(report): Json<Report>,
) -> ApiResult<Json<String>> {
    need_designer(&user)?;
    examine(&app, move || reporter_engine::script::write(&report)).await.map(Json)
}

/// More would be too slow to work with in the browser.
const MAX_DESIGNED: usize = 2000;

/// Runs a design script and returns the result as a report to go on with by drag and drop.
pub async fn design(
    State(app): State<Arc<App>>,
    user: User,
    Json(draft): Json<Draft>,
) -> ApiResult<Json<Report>> {
    let draft = check_draft(&app, &user, draft).await?;
    if draft.definition.design.is_none() {
        return Err(ApiError::Invalid("this report is not made by a script".into()));
    }
    let made =
        with_data(app, &user, draft.definition, draft.params, reporter_engine::design).await?;
    let components =
        made.page_header.items.len() + made.body.items.len() + made.page_footer.items.len();
    if components > MAX_DESIGNED {
        return Err(ApiError::Invalid(format!(
            "the script made {components} components, and drag and drop works with up to \
             {MAX_DESIGNED}; try values that give a shorter report"
        )));
    }
    Ok(Json(made))
}

#[derive(Deserialize)]
pub struct DataDraft {
    dataset: String,
    #[serde(flatten)]
    draft: Draft,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize)]
pub struct Sample {
    columns: Vec<SampleColumn>,
    pub rows: Vec<Vec<serde_json::Value>>,
    row_count: usize,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize)]
pub struct SampleColumn {
    name: String,
    #[serde(rename = "type")]
    data_type: DataType,
}

const SAMPLE_ROWS: usize = 50;

/// The columns and first rows of one dataset.
pub async fn sample_data(
    State(app): State<Arc<App>>,
    user: User,
    Json(form): Json<DataDraft>,
) -> ApiResult<Json<Sample>> {
    let draft = check_draft(&app, &user, form.draft).await?;
    sample(app, &user, draft.definition, &form.dataset, draft.params).await.map(Json)
}

/// Only the columns of a dataset, before a script changes them. They say nothing about its rows.
pub async fn columns(
    app: Arc<App>,
    user: &User,
    report: Report,
    dataset: &str,
    params: Supplied,
) -> ApiResult<Vec<SampleColumn>> {
    Ok(try_out(app, user, report, dataset, params, false).await?.columns)
}

pub async fn sample(
    app: Arc<App>,
    user: &User,
    report: Report,
    dataset: &str,
    params: Supplied,
) -> ApiResult<Sample> {
    try_out(app, user, report, dataset, params, true).await
}

async fn try_out(
    app: Arc<App>,
    user: &User,
    mut report: Report,
    dataset: &str,
    params: Supplied,
    values: bool,
) -> ApiResult<Sample> {
    // The columns are worth showing even before anyone has thought of values to try.
    for parameter in &mut report.parameters {
        parameter.required = false;
    }
    let timeout = app.config.run_timeout;
    let mut loader = loader(app, user, report).await?;
    loader.scripts = values;
    let table = tokio::time::timeout(timeout, async {
        let params = match values {
            true => loader.resolve(params).await?,
            false => loader.unchecked(params).await?,
        };
        loader.prepared(dataset, &params).await
    })
    .await
    .map_err(|_| ApiError::Invalid("loading the data took too long".into()))??;
    let columns = table.columns().iter();
    let rows = table.rows().iter().take(SAMPLE_ROWS);
    Ok(Sample {
        columns: columns
            .map(|c| SampleColumn { name: c.name.clone(), data_type: c.data_type })
            .collect(),
        rows: rows.map(|r| r.iter().map(|v| v.to_json()).collect()).collect(),
        row_count: table.rows().len(),
    })
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize, sqlx::FromRow)]
pub struct Run {
    id: Uuid,
    report_id: Option<Uuid>,
    name: String,
    #[cfg_attr(feature = "types", ts(as = "OutputFormat"))]
    format: String,
    status: String,
    error: Option<String>,
    #[cfg_attr(feature = "types", ts(as = "Vec<Problem>"))]
    problems: Db<serde_json::Value>,
    #[cfg_attr(feature = "types", ts(as = "Vec<reporter_engine::Warning>"))]
    warnings: Db<serde_json::Value>,
    pages: Option<i32>,
    created_at: DateTime<Utc>,
    finished_at: Option<DateTime<Utc>>,
}

/// People see only their own runs, without those of visitors of websites.
pub async fn list(State(app): State<Arc<App>>, user: User) -> ApiResult<Json<Vec<Run>>> {
    let sql = "SELECT * FROM runs WHERE user_id = $1 AND link_id IS NULL AND expires_at > now()
               ORDER BY created_at DESC LIMIT 50";
    Ok(Json(sqlx::query_as(sql).bind(user.id).fetch_all(&app.db).await?))
}

async fn own(app: &App, user: &User, id: Uuid) -> ApiResult<Run> {
    let sql = "SELECT * FROM runs WHERE id = $1 AND user_id = $2 AND expires_at > now()";
    Ok(sqlx::query_as(sql).bind(id).bind(user.id).fetch_one(&app.db).await?)
}

pub async fn status(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Run>> {
    own(&app, &user, id).await.map(Json)
}

pub async fn cancel(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    own(&app, &user, id).await?;
    app.active.cancel(id);
    Ok(StatusCode::NO_CONTENT)
}

impl Run {
    /// Without what is none of the business of somebody on another website. The owner of the key
    /// can look the number up.
    pub fn for_visitor(mut self, ask: &[String]) -> Self {
        self.warnings.0 = json!([]);
        if self.status != "failed" {
            return self;
        }
        let asked = |p: &serde_json::Value| ask.iter().any(|name| p["component"] == **name);
        let mut problems = self.problems.0.as_array().cloned().unwrap_or_default();
        // One that the visitor cannot correct says nothing to them.
        if problems.is_empty() || !problems.iter().all(asked) {
            problems.clear();
            self.error = Some(format!(
                "the report could not be made. If it stays like this, tell the people of this \
                 website, with the number {}",
                self.id
            ));
        }
        self.problems.0 = problems.into();
        self
    }

    /// The file that it made, or why there is none. `inline` lets a browser show it.
    pub async fn into_file(self, app: &App, inline: bool) -> ApiResult<Response> {
        match self.status.as_str() {
            "done" => {}
            "failed" => {
                let error = self.error.as_deref().unwrap_or(SERVER_FAULT);
                let status = match error {
                    SERVER_FAULT => StatusCode::INTERNAL_SERVER_ERROR,
                    _ => StatusCode::UNPROCESSABLE_ENTITY,
                };
                let body = json!({"error": error, "problems": self.problems.0});
                return Ok((status, Json(body)).into_response());
            }
            "cancelled" => return Err(ApiError::Conflict("the report was stopped".into())),
            _ => return Err(ApiError::Conflict("the report is not ready".into())),
        }
        let Run { id, name, format, .. } = self;
        let format = OutputFormat::from_name(&format)
            .ok_or_else(|| ApiError::Internal(format!("run {id} has format {format}")))?;
        let bytes = tokio::fs::read(output_path(app, id, format)).await?;
        let name = format!("{name}.{}", format.name());
        Ok(attachment(bytes, format.content_type(), &name, inline))
    }
}

/// The file a run made. A PDF may be shown by the browser; the others are always saved.
pub async fn file(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    let run = own(&app, &user, id).await?;
    let inline = run.format == OutputFormat::Pdf.name();
    run.into_file(&app, inline).await
}

/// Deletes expired sessions, API keys, access of AI tools and runs, and output files that no run refers to.
pub async fn clean_up(app: &App) -> ApiResult<()> {
    for sql in [
        "DELETE FROM sessions WHERE expires_at < now()",
        "DELETE FROM ai_access WHERE expires_at < now()",
        "DELETE FROM api_keys WHERE expires_at < now()",
        // For a while longer, their page says that they have ended.
        "DELETE FROM links WHERE expires_at < now() - interval '1 day'",
        "DELETE FROM ai_tokens WHERE expires_at < now()",
        "DELETE FROM oauth_codes WHERE expires_at < now()",
        // Anyone can register a tool. Most that nobody agrees to at once are never used.
        "DELETE FROM oauth_clients WHERE approved_at IS NULL AND created_at < now() - interval '1 day'",
        "DELETE FROM oauth_clients WHERE approved_at < now() - interval '1 year'",
    ] {
        sqlx::query(sql).execute(&app.db).await?;
    }
    sqlx::query(
        "DELETE FROM runs WHERE expires_at < now() AND status NOT IN ('queued', 'running')",
    )
    .execute(&app.db)
    .await?;
    let mut entries = tokio::fs::read_dir(app.config.data_dir.join("output")).await?;
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        // Leave anything this app did not name itself.
        let id = path.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse::<Uuid>().ok());
        let format = path.extension().and_then(|e| e.to_str()).and_then(OutputFormat::from_name);
        let (Some(id), Some(_)) = (id, format) else { continue };
        let known: bool = sqlx::query_scalar("SELECT EXISTS (SELECT FROM runs WHERE id = $1)")
            .bind(id)
            .fetch_one(&app.db)
            .await?;
        if !known {
            tokio::fs::remove_file(&path).await?;
        }
    }
    Ok(())
}
