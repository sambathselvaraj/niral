//! Reports that run by themselves and are sent by email.

use crate::App;
use crate::access::Access;
use crate::auth::{User, find_user};
use crate::content::need_report;
use crate::copies::{self, Copies};
use crate::error::{ApiError, ApiResult};
use crate::load::Supplied;
use crate::mail::{self, Mail, Settings};
use crate::mail_settings;
use crate::runs;
use crate::timing::Timing;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use lettre::Address;
use reporter_engine::OutputFormat;
use reporter_engine::model::Report;
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use sqlx::types::{Json as Db, Uuid};
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;

const MAX_RECIPIENTS: usize = 20;
/// Failures in a row after which a schedule is turned off.
const MAX_FAILURES: i32 = 5;

#[derive(Deserialize)]
pub struct ScheduleForm {
    timing: Timing,
    #[serde(default)]
    pub params: Supplied,
    pub format: OutputFormat,
    #[serde(default)]
    recipients: Vec<String>,
    /// Sends everyone a copy of their own instead of the same file to all `recipients`.
    #[serde(default)]
    pub copies: Option<Copies>,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub message: String,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize, sqlx::FromRow)]
pub struct Schedule {
    id: Uuid,
    report_id: Uuid,
    report: String,
    /// Whose rights it runs with.
    owner: String,
    mine: bool,
    #[cfg_attr(feature = "types", ts(as = "Timing"))]
    timing: Db<Timing>,
    #[cfg_attr(feature = "types", ts(as = "Supplied"))]
    params: Db<Supplied>,
    #[cfg_attr(feature = "types", ts(as = "OutputFormat"))]
    format: String,
    recipients: Vec<String>,
    #[cfg_attr(feature = "types", ts(as = "Option<Copies>"))]
    copies: Option<Db<Copies>>,
    /// How far the last send with `copies` got.
    copies_sent: i32,
    copies_missed: i32,
    copies_waiting: i32,
    subject: String,
    message: String,
    enabled: bool,
    next_run_at: DateTime<Utc>,
    last_run_at: Option<DateTime<Utc>>,
    last_status: Option<String>,
    last_error: Option<String>,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize)]
pub struct MailInfo {
    /// Whether this server can send email at all.
    available: bool,
    /// Where reports may be sent. Empty means anywhere.
    domains: Vec<String>,
}

pub async fn mail_info(State(app): State<Arc<App>>, _: User) -> ApiResult<Json<MailInfo>> {
    let domains = mail_settings::active(&app).await?.map(|m| m.domains);
    Ok(Json(MailInfo { available: domains.is_some(), domains: domains.unwrap_or_default() }))
}

/// People see their own schedules, and admins see all.
pub async fn list(State(app): State<Arc<App>>, user: User) -> ApiResult<Json<Vec<Schedule>>> {
    let sql = "SELECT s.*, r.name AS report, u.display_name AS owner, s.user_id = $1 AS mine, d.*
               FROM schedules s JOIN reports r ON r.id = s.report_id JOIN users u ON u.id = s.user_id
               CROSS JOIN LATERAL (
                   SELECT count(*) FILTER (WHERE status = 'sent')::int AS copies_sent,
                          count(*) FILTER (WHERE status IN ('failed', 'unknown'))::int AS copies_missed,
                          count(*) FILTER (WHERE status IN ('waiting', 'sending'))::int AS copies_waiting
                   FROM deliveries WHERE schedule_id = s.id) d
               WHERE s.user_id = $1 OR $2 ORDER BY r.name, s.created_at";
    let schedules = sqlx::query_as(sql).bind(user.id).bind(user.is_admin()).fetch_all(&app.db);
    Ok(Json(schedules.await?))
}

pub async fn settings(app: &App) -> ApiResult<Settings> {
    let missing = || ApiError::Invalid("email is not set up on this server".into());
    mail_settings::active(app).await?.ok_or_else(missing)
}

fn check_recipients(settings: &Settings, recipients: &[String]) -> ApiResult<Vec<String>> {
    if recipients.is_empty() || recipients.len() > MAX_RECIPIENTS {
        let message = format!("enter 1 to {MAX_RECIPIENTS} email addresses");
        return Err(ApiError::Invalid(message));
    }
    let mut checked: Vec<String> = Vec::new();
    for text in recipients {
        let address = settings.recipient(text).map_err(ApiError::Invalid)?.to_string();
        if !checked.iter().any(|c| c.eq_ignore_ascii_case(&address)) {
            checked.push(address);
        }
    }
    Ok(checked)
}

/// Checks everything that can be checked before the first run, and works out when that is.
async fn check(
    app: &Arc<App>,
    user: &User,
    report: Uuid,
    form: &mut ScheduleForm,
) -> ApiResult<DateTime<Utc>> {
    need_report(app, user, report, Access::Edit).await?;
    let settings = settings(app).await?;
    let next = form.timing.next_after(Utc::now()).map_err(ApiError::Invalid)?;
    match &form.copies {
        Some(copies) => {
            form.recipients.clear();
            // These come from the list.
            form.params.retain(|name, _| !copies.params.contains_key(name));
        }
        None => form.recipients = check_recipients(&settings, &form.recipients)?,
    }
    form.check_words()?;
    let definition = published(app, user, report).await?;
    let loader = runs::loader(app.clone(), user, definition).await?;
    match &form.copies {
        Some(copies) => drop(copies::complete(loader, &form.params, copies, &settings).await?),
        None => drop(loader.resolve(form.params.clone()).await?),
    }
    Ok(next)
}

impl ScheduleForm {
    pub fn check_words(&self) -> ApiResult<()> {
        if self.subject.chars().count() > 200 || self.message.chars().count() > 5000 {
            return Err(ApiError::Invalid("the subject or message is too long".into()));
        }
        Ok(())
    }
}

/// The published version, for somebody who is setting up a schedule.
pub async fn published(app: &App, user: &User, report: Uuid) -> ApiResult<Report> {
    match runs::published(app, user, report).await {
        Err(ApiError::NotFound) => {
            Err(ApiError::Invalid("publish the report before scheduling it".into()))
        }
        other => other,
    }
}

pub async fn create(
    State(app): State<Arc<App>>,
    user: User,
    Path(report): Path<Uuid>,
    Json(mut form): Json<ScheduleForm>,
) -> ApiResult<Json<Uuid>> {
    let next = check(&app, &user, report, &mut form).await?;
    let sql = "INSERT INTO schedules
        (report_id, user_id, timing, params, format, recipients, subject, message, next_run_at,
         copies)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING id";
    let id = sqlx::query_scalar(sql)
        .bind(report)
        .bind(user.id)
        .bind(Db(form.timing))
        .bind(Db(form.params))
        .bind(form.format.name())
        .bind(form.recipients)
        .bind(form.subject)
        .bind(form.message)
        .bind(next)
        .bind(form.copies.map(Db))
        .fetch_one(&app.db)
        .await?;
    Ok(Json(id))
}

/// Only the owner may change what is sent, because it is sent with their rights.
pub async fn update(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
    Json(mut form): Json<ScheduleForm>,
) -> ApiResult<StatusCode> {
    let sql = "SELECT report_id FROM schedules WHERE id = $1 AND user_id = $2";
    let report = sqlx::query_scalar(sql).bind(id).bind(user.id).fetch_one(&app.db).await?;
    let next = check(&app, &user, report, &mut form).await?;
    let mut tx = app.db.begin().await?;
    let sql = "SELECT copies, last_status IS NOT DISTINCT FROM 'running' FROM schedules
               WHERE id = $1 FOR UPDATE";
    let (copies, running): (Option<Db<Copies>>, bool) =
        sqlx::query_as(sql).bind(id).fetch_one(&mut *tx).await?;
    if copies.is_some() && running {
        let message = "it is being sent; stop it, or wait until it is done";
        return Err(ApiError::Conflict(message.into()));
    }
    if copies.map(|c| c.0) != form.copies {
        // With another list, the old values must not be sent again.
        let sql = "DELETE FROM deliveries WHERE schedule_id = $1";
        sqlx::query(sql).bind(id).execute(&mut *tx).await?;
    }
    let sql = "UPDATE schedules SET timing = $2, params = $3, format = $4, recipients = $5,
        subject = $6, message = $7, next_run_at = $8, copies = $9, failures = 0 WHERE id = $1";
    sqlx::query(sql)
        .bind(id)
        .bind(Db(form.timing))
        .bind(Db(form.params))
        .bind(form.format.name())
        .bind(form.recipients)
        .bind(form.subject)
        .bind(form.message)
        .bind(next)
        .bind(form.copies.map(Db))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Admins may stop anyone's schedule but start only their own.
pub async fn set_enabled(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
    Json(enabled): Json<bool>,
) -> ApiResult<StatusCode> {
    let sql = "SELECT timing FROM schedules WHERE id = $1 AND (user_id = $2 OR ($3 AND NOT $4))";
    let Db(timing): Db<Timing> = sqlx::query_scalar(sql)
        .bind(id)
        .bind(user.id)
        .bind(user.is_admin())
        .bind(enabled)
        .fetch_one(&app.db)
        .await?;
    // What was missed while it was off stays missed.
    let next = timing.next_after(Utc::now()).map_err(ApiError::Invalid)?;
    let sql = "UPDATE schedules SET enabled = $2, next_run_at = $3, failures = 0 WHERE id = $1";
    sqlx::query(sql).bind(id).bind(enabled).bind(next).execute(&app.db).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    let sql = "DELETE FROM schedules WHERE id = $1 AND (user_id = $2 OR $3)";
    let done = sqlx::query(sql).bind(id).bind(user.id).bind(user.is_admin()).execute(&app.db);
    if done.await?.rows_affected() == 0 {
        Err(ApiError::NotFound)
    } else {
        Ok(StatusCode::NO_CONTENT)
    }
}

/// Sends the report at once, without changing when it is due next.
pub async fn send_now(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    settings(&app).await?;
    let sql = "SELECT id FROM schedules WHERE id = $1 AND user_id = $2";
    sqlx::query(sql).bind(id).bind(user.id).fetch_one(&app.db).await?;
    mark_running(&mut *app.db.acquire().await?, id).await?;
    tokio::spawn(work(app, id, false));
    Ok(StatusCode::NO_CONTENT)
}

/// Whoever marks it is the one who sends.
pub async fn mark_running(db: &mut PgConnection, id: Uuid) -> ApiResult<()> {
    let sql = "UPDATE schedules SET last_status = 'running', last_run_at = now(), last_error = NULL
               WHERE id = $1 AND last_status IS DISTINCT FROM 'running'";
    if sqlx::query(sql).bind(id).execute(db).await?.rows_affected() == 0 {
        return Err(ApiError::Conflict("it is being sent already".into()));
    }
    Ok(())
}

/// Starts what is due at `now`. Missed times, such as while the server was off, count once.
pub async fn tick(app: &Arc<App>, now: DateTime<Utc>) -> ApiResult<Vec<JoinHandle<()>>> {
    let mut started = Vec::new();
    // What is due waits until email is turned on again.
    if mail_settings::active(app).await?.is_none() {
        return Ok(started);
    }
    // Copies wait for those being sent already, so that nobody gets both.
    let sql = "SELECT id, timing, next_run_at FROM schedules WHERE enabled AND next_run_at <= $1
               AND (copies IS NULL OR last_status IS DISTINCT FROM 'running')
               ORDER BY next_run_at";
    let due: Vec<(Uuid, Db<Timing>, DateTime<Utc>)> =
        sqlx::query_as(sql).bind(now).fetch_all(&app.db).await?;
    for (id, Db(timing), due_at) in due {
        let next = match timing.next_after(now) {
            Ok(next) => next,
            Err(message) => {
                let sql = "UPDATE schedules SET enabled = false, last_status = 'failed',
                           last_error = $2 WHERE id = $1";
                sqlx::query(sql).bind(id).bind(message).execute(&app.db).await?;
                continue;
            }
        };
        // Whoever moves the due time on is the one who sends. That comes first, because after a
        // crash a missing report is better than one that is sent over and over.
        let sql =
            "UPDATE schedules SET next_run_at = $3, last_run_at = $4, last_status = 'running',
                   last_error = NULL WHERE id = $1 AND next_run_at = $2 AND enabled
                   AND (copies IS NULL OR last_status IS DISTINCT FROM 'running')";
        let claimed = sqlx::query(sql).bind(id).bind(due_at).bind(next).bind(now).execute(&app.db);
        if claimed.await?.rows_affected() == 1 {
            started.push(tokio::spawn(work(app.clone(), id, false)));
        }
    }
    Ok(started)
}

pub async fn run_regularly(app: Arc<App>) {
    let mut timer = tokio::time::interval(Duration::from_secs(15));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        timer.tick().await;
        if let Err(e) = tick(&app, Utc::now()).await {
            tracing::error!("looking for due schedules failed: {e}");
        }
    }
}

/// Runs and sends a schedule that was marked as running, and records how it went. `again` is
/// only for the copies that wait to be sent once more.
pub async fn work(app: Arc<App>, id: Uuid, again: bool) {
    // A task of its own, so that even a panic is recorded.
    let result = match tokio::spawn(deliver(app.clone(), id, again)).await {
        Ok(result) => result,
        Err(e) => {
            tracing::error!("schedule {id} stopped: {e}");
            if let Err(e) = copies::settle(&app, Some(id), runs::SERVER_FAULT).await {
                tracing::error!("the copies of schedule {id} were not recorded: {e}");
            }
            Err(runs::SERVER_FAULT.into())
        }
    };
    let (status, error) = match result {
        Ok(Outcome { missed: 0, .. }) => ("sent", None),
        Ok(Outcome { sent: 0, why, .. }) => ("failed", Some(why)),
        Ok(Outcome { why, .. }) => ("partial", Some(why)),
        Err(message) => ("failed", Some(message)),
    };
    let sql = "UPDATE schedules SET last_status = $2, last_error = $3,
        failures = CASE WHEN $2 = 'failed' THEN failures + 1 ELSE 0 END,
        enabled = enabled AND NOT ($2 = 'failed' AND failures + 1 >= $4) WHERE id = $1";
    let saved = sqlx::query(sql).bind(id).bind(status).bind(error).bind(MAX_FAILURES);
    if let Err(e) = saved.execute(&app.db).await {
        tracing::error!("the result of schedule {id} was not recorded: {e}");
    }
}

/// How many people got it.
pub struct Outcome {
    pub sent: usize,
    pub missed: usize,
    /// Why some did not get it.
    pub why: String,
}

#[derive(sqlx::FromRow)]
pub struct Order {
    pub report_id: Uuid,
    user_id: Uuid,
    pub params: Db<Supplied>,
    pub format: String,
    recipients: Vec<String>,
    copies: Option<Db<Copies>>,
    pub subject: String,
    pub message: String,
}

/// An error as the owner of a schedule sees it.
pub fn shown(id: Uuid, error: ApiError) -> String {
    match error {
        ApiError::Internal(message) => {
            tracing::error!("schedule {id}: {message}");
            runs::SERVER_FAULT.to_owned()
        }
        ApiError::Problems(problems) => {
            let lines = problems.iter().map(|p| format!("{}: {}", p.component, p.message));
            lines.collect::<Vec<_>>().join("\n")
        }
        other => other.to_string(),
    }
}

async fn deliver(app: Arc<App>, id: Uuid, again: bool) -> Result<Outcome, String> {
    let shown = |e: ApiError| shown(id, e);
    let sql = "SELECT report_id, user_id, params, format, recipients, copies, subject, message
               FROM schedules WHERE id = $1";
    let mut order: Order =
        sqlx::query_as(sql).bind(id).fetch_one(&app.db).await.map_err(|e| shown(e.into()))?;
    if let Some(Db(copies)) = order.copies.take() {
        return copies::deliver(&app, id, &order, &copies, again).await;
    }
    let settings = settings(&app).await.map_err(shown)?;
    let mut refused = Vec::new();
    let mut recipients = Vec::new();
    for text in &order.recipients {
        // The allowed domains may have changed.
        match (settings.recipient(text), text.parse::<Address>()) {
            (Ok(address), _) => recipients.push(address),
            (Err(why), Ok(address)) => refused.push((address, why)),
            (Err(why), Err(_)) => return Err(why),
        }
    }
    let sent = if recipients.is_empty() {
        0
    } else {
        let owner = order.owner(&app, id).await?;
        let report = order.report(&app, id, &owner).await?;
        let (name, format) = (report.name.clone(), order.format()?);
        let params = order.params.0.clone();
        let path = runs::scheduled(&app, &owner, order.report_id, report, params, format)
            .await
            .map_err(shown)??;

        // Files are only held in memory while they are being sent.
        let _permit = app.mailing.acquire().await.map_err(|e| e.to_string())?;
        let size = tokio::fs::metadata(&path).await.map_err(|e| shown(e.into()))?.len();
        check_size(&settings, size)?;
        let bytes = tokio::fs::read(&path).await.map_err(|e| shown(e.into()))?;
        let mail = compose(&app, &order.subject, &order.message, &name, format, bytes);
        let failed = mail::send(&settings, &app.config.public_url, &recipients, mail).await?;
        let sent = recipients.len() - failed.len();
        refused.extend(failed);
        sent
    };
    let why: Vec<_> = refused.iter().map(|(a, why)| format!("{a}: {why}")).collect();
    Ok(Outcome { sent, missed: refused.len(), why: why.join("\n") })
}

impl Order {
    /// The owner may have lost rights since, and nobody is signed in to notice.
    pub async fn owner(&self, app: &App, id: Uuid) -> Result<User, String> {
        let owner = find_user(app, self.user_id).await.map_err(|e| shown(id, e))?;
        if owner.disabled {
            return Err("the owner's account is turned off".into());
        }
        match need_report(app, &owner, self.report_id, Access::Edit).await {
            Ok(()) => Ok(owner),
            Err(ApiError::NotFound | ApiError::Forbidden(_)) => {
                Err("the owner may no longer change this report".into())
            }
            Err(e) => Err(shown(id, e)),
        }
    }

    pub async fn report(&self, app: &App, id: Uuid, owner: &User) -> Result<Report, String> {
        match runs::published(app, owner, self.report_id).await {
            Err(ApiError::NotFound) => Err("the report is not published".into()),
            other => other.map_err(|e| shown(id, e)),
        }
    }

    pub fn format(&self) -> Result<OutputFormat, String> {
        OutputFormat::from_name(&self.format).ok_or_else(|| "the file format is unknown".into())
    }
}

pub fn check_size(settings: &Settings, size: u64) -> Result<(), String> {
    let mb = |bytes: u64| bytes.div_ceil(100_000) as f64 / 10.0;
    if size > settings.max_bytes {
        return Err(format!(
            "the file has {} MB, and at most {} MB can be sent by email",
            mb(size),
            mb(settings.max_bytes)
        ));
    }
    Ok(())
}

/// The email around a finished file of the report `name`.
pub fn compose(
    app: &App,
    subject: &str,
    message: &str,
    name: &str,
    format: OutputFormat,
    bytes: Vec<u8>,
) -> Mail {
    let (subject, message) = (subject.trim(), message.trim());
    Mail {
        subject: if subject.is_empty() { name } else { subject }.to_owned(),
        text: format!(
            "{message}{}The report \"{name}\" is attached.\n\nSent by Niral, {}\n",
            if message.is_empty() { "" } else { "\n\n" },
            app.config.public_url
        ),
        file_name: format!("{name}.{}", format.name()),
        content_type: format.content_type(),
        bytes,
    }
}
