//! Reports that run by themselves and are sent by email.

use crate::App;
use crate::access::Access;
use crate::auth::{User, find_user};
use crate::content::need_report;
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
use serde::{Deserialize, Serialize};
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
    params: Supplied,
    format: OutputFormat,
    recipients: Vec<String>,
    #[serde(default)]
    subject: String,
    #[serde(default)]
    message: String,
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
    let sql = "SELECT s.*, r.name AS report, u.display_name AS owner, s.user_id = $1 AS mine
               FROM schedules s JOIN reports r ON r.id = s.report_id JOIN users u ON u.id = s.user_id
               WHERE s.user_id = $1 OR $2 ORDER BY r.name, s.created_at";
    let schedules = sqlx::query_as(sql).bind(user.id).bind(user.is_admin()).fetch_all(&app.db);
    Ok(Json(schedules.await?))
}

async fn settings(app: &App) -> ApiResult<Settings> {
    let missing = || ApiError::Invalid("email is not set up on this server".into());
    mail_settings::active(app).await?.ok_or_else(missing)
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
    if form.recipients.is_empty() || form.recipients.len() > MAX_RECIPIENTS {
        let message = format!("enter 1 to {MAX_RECIPIENTS} email addresses");
        return Err(ApiError::Invalid(message));
    }
    let mut checked: Vec<String> = Vec::new();
    for text in &form.recipients {
        let address = settings.recipient(text).map_err(ApiError::Invalid)?.to_string();
        if !checked.iter().any(|c| c.eq_ignore_ascii_case(&address)) {
            checked.push(address);
        }
    }
    form.recipients = checked;
    if form.subject.chars().count() > 200 || form.message.chars().count() > 5000 {
        return Err(ApiError::Invalid("the subject or message is too long".into()));
    }
    let definition = match runs::published(app, user, report).await {
        Err(ApiError::NotFound) => {
            return Err(ApiError::Invalid("publish the report before scheduling it".into()));
        }
        other => other?,
    };
    runs::loader(app.clone(), user, definition).await?.resolve(form.params.clone()).await?;
    Ok(next)
}

pub async fn create(
    State(app): State<Arc<App>>,
    user: User,
    Path(report): Path<Uuid>,
    Json(mut form): Json<ScheduleForm>,
) -> ApiResult<Json<Uuid>> {
    let next = check(&app, &user, report, &mut form).await?;
    let sql = "INSERT INTO schedules
        (report_id, user_id, timing, params, format, recipients, subject, message, next_run_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING id";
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
    let sql = "UPDATE schedules SET timing = $2, params = $3, format = $4, recipients = $5,
        subject = $6, message = $7, next_run_at = $8, failures = 0 WHERE id = $1";
    sqlx::query(sql)
        .bind(id)
        .bind(Db(form.timing))
        .bind(Db(form.params))
        .bind(form.format.name())
        .bind(form.recipients)
        .bind(form.subject)
        .bind(form.message)
        .bind(next)
        .execute(&app.db)
        .await?;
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
    let sql = "UPDATE schedules SET last_status = 'running', last_run_at = now(), last_error = NULL
               WHERE id = $1 AND last_status IS DISTINCT FROM 'running'";
    if sqlx::query(sql).bind(id).execute(&app.db).await?.rows_affected() == 0 {
        return Err(ApiError::Conflict("it is being sent already".into()));
    }
    tokio::spawn(work(app, id));
    Ok(StatusCode::NO_CONTENT)
}

/// Starts what is due at `now`. Missed times, such as while the server was off, count once.
pub async fn tick(app: &Arc<App>, now: DateTime<Utc>) -> ApiResult<Vec<JoinHandle<()>>> {
    let mut started = Vec::new();
    // What is due waits until email is turned on again.
    if mail_settings::active(app).await?.is_none() {
        return Ok(started);
    }
    let sql = "SELECT id, timing, next_run_at FROM schedules WHERE enabled AND next_run_at <= $1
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
                   last_error = NULL WHERE id = $1 AND next_run_at = $2 AND enabled";
        let claimed = sqlx::query(sql).bind(id).bind(due_at).bind(next).bind(now).execute(&app.db);
        if claimed.await?.rows_affected() == 1 {
            started.push(tokio::spawn(work(app.clone(), id)));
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

/// Runs and sends a schedule that was marked as running, and records how it went.
async fn work(app: Arc<App>, id: Uuid) {
    // A task of its own, so that even a panic is recorded.
    let result = tokio::spawn(deliver(app.clone(), id)).await.unwrap_or_else(|e| {
        tracing::error!("schedule {id} stopped: {e}");
        Err("something went wrong on the server".into())
    });
    let list = |refused: &[(Address, String)]| {
        refused.iter().map(|(a, why)| format!("{a}: {why}")).collect::<Vec<_>>().join("\n")
    };
    let (status, error) = match &result {
        Ok(Delivered { refused, .. }) if refused.is_empty() => ("sent", None),
        Ok(Delivered { refused, sent: 0 }) => ("failed", Some(list(refused))),
        Ok(Delivered { refused, .. }) => ("partial", Some(list(refused))),
        Err(message) => ("failed", Some(message.clone())),
    };
    let sql = "UPDATE schedules SET last_status = $2, last_error = $3,
        failures = CASE WHEN $2 = 'failed' THEN failures + 1 ELSE 0 END,
        enabled = enabled AND NOT ($2 = 'failed' AND failures + 1 >= $4) WHERE id = $1";
    let saved = sqlx::query(sql).bind(id).bind(status).bind(error).bind(MAX_FAILURES);
    if let Err(e) = saved.execute(&app.db).await {
        tracing::error!("the result of schedule {id} was not recorded: {e}");
    }
}

struct Delivered {
    sent: usize,
    refused: Vec<(Address, String)>,
}

#[derive(sqlx::FromRow)]
struct Order {
    report_id: Uuid,
    user_id: Uuid,
    params: Db<Supplied>,
    format: String,
    recipients: Vec<String>,
    subject: String,
    message: String,
}

async fn deliver(app: Arc<App>, id: Uuid) -> Result<Delivered, String> {
    let shown = |e: ApiError| match e {
        ApiError::Internal(message) => {
            tracing::error!("schedule {id}: {message}");
            "something went wrong on the server".to_owned()
        }
        other => other.to_string(),
    };
    let sql = "SELECT report_id, user_id, params, format, recipients, subject, message
               FROM schedules WHERE id = $1";
    let order: Order =
        sqlx::query_as(sql).bind(id).fetch_one(&app.db).await.map_err(|e| shown(e.into()))?;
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
    if recipients.is_empty() {
        return Ok(Delivered { sent: 0, refused });
    }

    // The owner may have lost rights since, and nobody is signed in to notice.
    let owner = find_user(&app, order.user_id).await.map_err(shown)?;
    if owner.disabled {
        return Err("the owner's account is turned off".into());
    }
    match need_report(&app, &owner, order.report_id, Access::Edit).await {
        Err(ApiError::NotFound | ApiError::Forbidden(_)) => {
            return Err("the owner may no longer change this report".into());
        }
        other => other.map_err(shown)?,
    }
    let report = match runs::published(&app, &owner, order.report_id).await {
        Err(ApiError::NotFound) => return Err("the report is not published".into()),
        other => other.map_err(shown)?,
    };
    let format = OutputFormat::from_name(&order.format).ok_or("the file format is unknown")?;
    let name = report.name.clone();
    let path = runs::scheduled(&app, &owner, order.report_id, report, order.params.0, format)
        .await
        .map_err(shown)??;

    // Files are only held in memory while they are being sent.
    let _permit = app.mailing.acquire().await.map_err(|e| e.to_string())?;
    let size = tokio::fs::metadata(&path).await.map_err(|e| shown(e.into()))?.len();
    if size > settings.max_bytes {
        let mb = |bytes: u64| bytes.div_ceil(100_000) as f64 / 10.0;
        return Err(format!(
            "the file has {} MB, and at most {} MB can be sent by email",
            mb(size),
            mb(settings.max_bytes)
        ));
    }
    let bytes = tokio::fs::read(&path).await.map_err(|e| shown(e.into()))?;
    let text = format!(
        "{}{}The report \"{name}\" is attached.\n\nSent by Niral, {}\n",
        order.message.trim_end(),
        if order.message.trim().is_empty() { "" } else { "\n\n" },
        app.config.public_url
    );
    let subject = order.subject.trim();
    let mail = Mail {
        subject: if subject.is_empty() { name.clone() } else { subject.to_owned() },
        text,
        file_name: format!("{name}.{}", format.name()),
        content_type: format.content_type(),
        bytes,
    };
    let failed = mail::send(&settings, &app.config.public_url, &recipients, mail).await?;
    let sent = recipients.len() - failed.len();
    refused.extend(failed);
    Ok(Delivered { sent, refused })
}
