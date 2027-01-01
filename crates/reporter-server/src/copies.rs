//! Schedules that send everyone a copy of their own, with values from their row of a dataset.
//!
//! The worst that can happen is that somebody gets the data of somebody else. So the whole list
//! is checked before anything is sent, and a row with a doubtful value stops all of it.

use crate::App;
use crate::access::{Access, StopOnDrop};
use crate::auth::User;
use crate::content::need_report;
use crate::error::{ApiError, ApiResult};
use crate::load::{Loader, Supplied};
use crate::mail::{ATTEMPTS, Failure, Letter, Sender, Settings};
use crate::runs;
use crate::schedules::{self, Order, Outcome, ScheduleForm, check_size, compose, shown};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use reporter_engine::model::Report;
use reporter_engine::value::DataTable;
use reporter_engine::{OutputFormat, resolve_params};
use serde::{Deserialize, Serialize};
use sqlx::types::{Json as Db, Uuid};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

/// Mail providers turn accounts off that send much more at once.
const MAX_COPIES: usize = 500;
/// So many failures one after another mean that the rest would fail too.
const IN_A_ROW: usize = 5;
/// Nobody reads more of them.
const MAX_PROBLEMS: usize = 10;

/// Where a schedule finds the people and what each of them gets.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Copies {
    /// A dataset of the report with a row for each copy.
    dataset: String,
    /// Its column with the email addresses.
    address: String,
    /// The columns that fill in parameters, by the names of the parameters.
    pub params: BTreeMap<String, String>,
}

/// One email with one file.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, Serialize)]
pub struct Copy {
    address: String,
    /// Only the values from this person's row.
    params: Supplied,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Default, Serialize)]
pub struct CopyList {
    columns: Vec<String>,
    /// Empty until it is known where the addresses and values are.
    copies: Vec<Copy>,
    /// Anything here means that nothing is sent.
    problems: Vec<String>,
}

/// Reads the list as it is now, and checks all of it.
async fn read(
    mut loader: Loader,
    fixed: &Supplied,
    copies: &Copies,
    settings: &Settings,
) -> ApiResult<CopyList> {
    let _stop = StopOnDrop(loader.control.clone());
    let report = loader.report.clone();
    if let Some(name) =
        copies.params.keys().find(|name| !report.parameters.iter().any(|p| p.name == **name))
    {
        return Err(ApiError::Invalid(format!("the report has no parameter \"{name}\"")));
    }
    let mut fixed = fixed.clone();
    fixed.retain(|name, _| !copies.params.contains_key(name));
    // The values that come from the list are not there yet when it is read.
    let mut before = (*report).clone();
    for p in &mut before.parameters {
        p.required = false;
        if copies.params.contains_key(&p.name) {
            p.default = None;
            p.default_from = None;
        }
    }
    loader.report = Arc::new(before);
    let table = tokio::time::timeout(loader.app.config.run_timeout, async {
        let params = loader.unchecked(loader.started(fixed.clone()).await?).await?;
        loader.prepared(&copies.dataset, &params).await
    })
    .await
    .map_err(|_| ApiError::Invalid("reading the list took too long".into()))??;

    let columns = table.columns().iter().map(|c| c.name.clone()).collect();
    let mut list = CopyList { columns, ..CopyList::default() };
    if copies.address.is_empty() || copies.params.is_empty() {
        return Ok(list);
    }
    for column in std::iter::once(&copies.address).chain(copies.params.values()) {
        if !list.columns.contains(column) {
            let message = format!("the dataset \"{}\" has no column \"{column}\"", copies.dataset);
            return Err(ApiError::Invalid(message));
        }
    }
    let (found, mut problems) = rows(&table, copies, settings);
    if found.len() > MAX_COPIES {
        problems.insert(
            0,
            format!("the list has {} copies, and up to {MAX_COPIES} can be sent", found.len()),
        );
    } else {
        let (user, run_at) = (loader.user.clone(), loader.run_at);
        let check = found.clone();
        let report = without_starts(&report);
        let wrong = loader.blocking(move || {
            let mut wrong = Vec::new();
            for (row, copy) in &check {
                let params = merged(&fixed, &copy.params);
                for p in resolve_params(&report, &params, &user, run_at).err().unwrap_or_default() {
                    wrong.push(format!(
                        "row {row}, {}: {}: {}",
                        copy.address, p.component, p.message
                    ));
                }
            }
            wrong
        });
        problems.extend(wrong.await?);
    }
    let more = problems.len().saturating_sub(MAX_PROBLEMS);
    problems.truncate(MAX_PROBLEMS);
    if more > 0 {
        problems.push(format!("and {more} more"));
    }
    list.copies = found.into_iter().take(MAX_COPIES).map(|(_, copy)| copy).collect();
    list.problems = problems;
    Ok(list)
}

/// The copies with the numbers of their rows, and what is wrong with the other rows.
fn rows(
    table: &DataTable,
    copies: &Copies,
    settings: &Settings,
) -> (Vec<(usize, Copy)>, Vec<String>) {
    let mut found = Vec::new();
    let mut problems = Vec::new();
    let mut seen = HashSet::new();
    let cell = |row, column: &str| {
        let value = table.get(row, column)?;
        let blank = value.is_null() || value.to_plain_text().trim().is_empty();
        (!blank).then_some(value)
    };
    'rows: for row in 0..table.rows().len() {
        let number = row + 1;
        let Some(address) = cell(row, &copies.address) else {
            problems.push(format!("row {number}: there is no email address"));
            continue;
        };
        let address = match settings.recipient(&address.to_plain_text()) {
            Ok(address) => address.to_string(),
            Err(why) => {
                problems.push(format!("row {number}: {why}"));
                continue;
            }
        };
        let mut params = Supplied::new();
        for (name, column) in &copies.params {
            // An empty value would mean the default of the report, and often that is everything.
            let Some(value) = cell(row, column) else {
                problems.push(format!("row {number}, {address}: \"{column}\" is empty"));
                continue 'rows;
            };
            params.insert(name.clone(), value.to_json());
        }
        // The same person with the same values needs only one.
        let key = (address.to_lowercase(), serde_json::to_string(&params).unwrap_or_default());
        if seen.insert(key) {
            found.push((number, Copy { address, params }));
        }
    }
    (found, problems)
}

/// For checking values without reading the ones to start with from a database, which can be missing
/// then.
pub fn without_starts(report: &Report) -> Report {
    let mut report = report.clone();
    report.parameters.iter_mut().filter(|p| p.default_from.is_some()).for_each(|p| {
        p.required = false;
    });
    report
}

fn merged(fixed: &Supplied, own: &Supplied) -> Supplied {
    fixed.iter().chain(own).map(|(name, value)| (name.clone(), value.clone())).collect()
}

/// The copies to send, or why nothing can be sent.
pub async fn complete(
    loader: Loader,
    fixed: &Supplied,
    copies: &Copies,
    settings: &Settings,
) -> ApiResult<Vec<Copy>> {
    if copies.address.is_empty() {
        return Err(ApiError::Invalid("choose the column with the email addresses".into()));
    }
    if copies.params.is_empty() {
        let message = "choose at least one value that comes from the list; otherwise everybody \
                       gets the same";
        return Err(ApiError::Invalid(message.into()));
    }
    let list = read(loader, fixed, copies, settings).await?;
    if list.problems.is_empty() {
        Ok(list.copies)
    } else {
        let problems = list.problems.join("\n");
        Err(ApiError::Invalid(format!("the list has problems, so nothing is sent:\n{problems}")))
    }
}

/// The datasets of the published report, for choosing the one with the people.
pub async fn datasets(
    State(app): State<Arc<App>>,
    user: User,
    Path(report): Path<Uuid>,
) -> ApiResult<Json<Vec<String>>> {
    need_report(&app, &user, report, Access::Edit).await?;
    let definition = schedules::published(&app, &user, report).await?;
    Ok(Json(definition.datasets.into_iter().map(|d| d.name).collect()))
}

#[derive(Deserialize)]
pub struct PreviewForm {
    #[serde(default)]
    params: Supplied,
    copies: Copies,
}

/// Who would get what if it were sent now.
pub async fn preview(
    State(app): State<Arc<App>>,
    user: User,
    Path(report): Path<Uuid>,
    Json(form): Json<PreviewForm>,
) -> ApiResult<Json<CopyList>> {
    need_report(&app, &user, report, Access::Edit).await?;
    let settings = schedules::settings(&app).await?;
    let definition = schedules::published(&app, &user, report).await?;
    let loader = runs::loader(app.clone(), &user, definition).await?;
    read(loader, &form.params, &form.copies, &settings).await.map(Json)
}

#[derive(Deserialize)]
pub struct TestForm {
    #[serde(flatten)]
    form: ScheduleForm,
    /// Who gets the test, instead of the person on the list.
    to: String,
    /// Which copy of the list, counted from 0.
    copy: usize,
}

/// Sends somebody's copy to the person who is setting up the schedule.
pub async fn test(
    State(app): State<Arc<App>>,
    user: User,
    Path(report): Path<Uuid>,
    Json(TestForm { form, to, copy }): Json<TestForm>,
) -> ApiResult<StatusCode> {
    need_report(&app, &user, report, Access::Edit).await?;
    let settings = schedules::settings(&app).await?;
    let to = settings.recipient(&to).map_err(ApiError::Invalid)?;
    form.check_words()?;
    let copies = form.copies.ok_or_else(|| ApiError::Invalid("choose the list first".into()))?;
    let definition = schedules::published(&app, &user, report).await?;
    let loader = runs::loader(app.clone(), &user, definition.clone()).await?;
    let list = complete(loader, &form.params, &copies, &settings).await?;
    let gone = || ApiError::Conflict("the list has changed; look at it again".into());
    let copy = list.get(copy).ok_or_else(gone)?;

    let name = definition.name.clone();
    let params = merged(&form.params, &copy.params);
    let bytes = runs::unrecorded(&app, &user, definition, params, form.format).await?;
    let _permit = app.mailing.acquire().await.map_err(|e| ApiError::Internal(e.to_string()))?;
    check_size(&settings, bytes.len() as u64).map_err(ApiError::Invalid)?;
    let note = format!("This is a test. It is the copy for {}.", copy.address);
    let message = format!("{note}\n\n{}", form.message.trim());
    let mut mail = compose(&app, &form.subject, &message, &name, form.format, bytes);
    mail.subject = format!("Test: {}", mail.subject);
    let letter = Letter::try_from(mail).map_err(ApiError::Internal)?;
    let sender = Sender::new(&settings, &app.config.public_url).map_err(ApiError::Invalid)?;
    sender.turn().await;
    let sent = sender.attempt(Uuid::new_v4(), &to, &letter).await;
    sent.map_err(|e| ApiError::Invalid(e.why))?;
    Ok(StatusCode::NO_CONTENT)
}

/// Sends the copies of a schedule that was marked as running: everything on the list, or with
/// `again` only those that wait to be sent once more.
pub async fn deliver(
    app: &Arc<App>,
    id: Uuid,
    order: &Order,
    copies: &Copies,
    again: bool,
) -> Result<Outcome, String> {
    let result = send(app, id, order, copies, again).await;
    let left = result.as_ref().err().map_or("it was not sent", String::as_str);
    settle(app, Some(id), left).await.map_err(|e| shown(id, e))?;
    let sql = "SELECT count(*) FILTER (WHERE status = 'sent'), count(*) FROM deliveries
               WHERE schedule_id = $1";
    let (sent, all): (i64, i64) =
        sqlx::query_as(sql).bind(id).fetch_one(&app.db).await.map_err(|e| shown(id, e.into()))?;
    let missed = all - sent;
    match result {
        // It ended before there was anything to send.
        Err(why) if all == 0 => Err(why),
        result => {
            let mut why = format!("{missed} of {all} copies were not sent");
            if let Err(reason) = result {
                why = format!("{why}: {reason}");
            }
            Ok(Outcome { sent: sent as usize, missed: missed as usize, why })
        }
    }
}

/// Records copies whose sending ended before its time, of one schedule or of all.
pub async fn settle(app: &App, schedule: Option<Uuid>, why: &str) -> ApiResult<()> {
    let sql = "UPDATE deliveries SET finished_at = now(),
        status = CASE status WHEN 'waiting' THEN 'failed' ELSE 'unknown' END,
        error = CASE status WHEN 'waiting' THEN $2
                ELSE 'it was cut short while being sent, so it may have arrived' END
        WHERE status IN ('waiting', 'sending') AND ($1::uuid IS NULL OR schedule_id = $1)";
    sqlx::query(sql).bind(schedule).bind(why).execute(&app.db).await?;
    Ok(())
}

#[derive(sqlx::FromRow)]
struct Waiting {
    id: Uuid,
    address: String,
    params: Db<Supplied>,
}

async fn send(
    app: &Arc<App>,
    id: Uuid,
    order: &Order,
    copies: &Copies,
    again: bool,
) -> Result<(), String> {
    let shown = |e: ApiError| shown(id, e);
    if !again {
        // Also when the list turns out to be wrong. The people of last time are not this one's.
        let sql = "DELETE FROM deliveries WHERE schedule_id = $1";
        sqlx::query(sql).bind(id).execute(&app.db).await.map_err(|e| shown(e.into()))?;
    }
    let settings = schedules::settings(app).await.map_err(shown)?;
    let owner = order.owner(app, id).await?;
    let report = order.report(app, id, &owner).await?;
    let format = order.format()?;
    if !again {
        let loader = runs::patient_loader(app.clone(), &owner, report.clone()).await;
        let list = complete(loader.map_err(shown)?, &order.params, copies, &settings).await;
        record(app, id, list.map_err(shown)?).await.map_err(shown)?;
    }
    let round = Round {
        app,
        id,
        order,
        report,
        format,
        settings: &settings,
        sender: Sender::new(&settings, &app.config.public_url)?,
    };
    for attempt in 1..=ATTEMPTS {
        let last = attempt == ATTEMPTS;
        if !round.run(last).await? {
            break;
        }
        if !last {
            tokio::time::sleep(settings.retry_after * attempt).await;
        }
    }
    Ok(())
}

/// Before anything is sent, so that a restart cannot lose track of who got theirs.
async fn record(app: &App, id: Uuid, copies: Vec<Copy>) -> ApiResult<()> {
    let positions: Vec<i32> = (0..copies.len() as i32).collect();
    let (addresses, params): (Vec<_>, Vec<_>) =
        copies.into_iter().map(|c| (c.address, Db(c.params))).unzip();
    let sql = "INSERT INTO deliveries (schedule_id, position, address, params)
               SELECT $1, * FROM unnest($2::int[], $3::text[], $4::jsonb[])";
    sqlx::query(sql).bind(id).bind(positions).bind(addresses).bind(params).execute(&app.db).await?;
    Ok(())
}

/// One time through all copies that wait.
struct Round<'a> {
    app: &'a Arc<App>,
    id: Uuid,
    order: &'a Order,
    report: Report,
    format: OutputFormat,
    settings: &'a Settings,
    sender: Sender<'a>,
}

impl Round<'_> {
    /// Returns whether some should be tried again later. An error ends it for all that are left.
    async fn run(&self, last: bool) -> Result<bool, String> {
        let shown = |e: sqlx::Error| shown(self.id, e.into());
        let sql = "SELECT id, address, params FROM deliveries
                   WHERE schedule_id = $1 AND status = 'waiting' ORDER BY position";
        let waiting: Vec<Waiting> =
            sqlx::query_as(sql).bind(self.id).fetch_all(&self.app.db).await.map_err(shown)?;
        let mut later = false;
        let mut in_a_row = 0;
        for copy in waiting {
            let Err(failure) = self.send(&copy).await? else {
                in_a_row = 0;
                continue;
            };
            let again = failure.passing && !last;
            later |= again;
            let sql = "UPDATE deliveries SET status = $2, error = $3,
                       finished_at = CASE WHEN $2 = 'failed' THEN now() END WHERE id = $1";
            sqlx::query(sql)
                .bind(copy.id)
                .bind(if again { "waiting" } else { "failed" })
                .bind(&failure.why)
                .execute(&self.app.db)
                .await
                .map_err(shown)?;
            if failure.address {
                continue;
            }
            in_a_row += 1;
            if in_a_row == IN_A_ROW {
                if again {
                    break;
                }
                return Err(format!("{IN_A_ROW} in a row failed, the last with: {}", failure.why));
            }
        }
        Ok(later)
    }

    /// Makes and sends one copy, unless it was stopped. The outer error is one for all copies.
    async fn send(&self, copy: &Waiting) -> Result<Result<(), Failure>, String> {
        let app = self.app;
        let shown = |e: sqlx::Error| shown(self.id, e.into());
        let sql = "SELECT EXISTS (SELECT FROM deliveries WHERE id = $1 AND status = 'waiting')";
        let wanted: bool =
            sqlx::query_scalar(sql).bind(copy.id).fetch_one(&app.db).await.map_err(shown)?;
        if !wanted {
            return Ok(Ok(()));
        }
        // Hundreds of copies take a while, and rights may end meanwhile.
        let owner = self.order.owner(app, self.id).await?;
        let failed = |why, address| Ok(Err(Failure { why, passing: false, address }));
        let to = match self.settings.recipient(&copy.address) {
            Ok(to) => to,
            Err(why) => return failed(why, true),
        };
        let params = merged(&self.order.params, &copy.params);
        let made = runs::unrecorded(app, &owner, self.report.clone(), params, self.format).await;
        let bytes = match made {
            Ok(bytes) => bytes,
            Err(e) => return failed(schedules::shown(self.id, e), false),
        };
        if let Err(why) = check_size(self.settings, bytes.len() as u64) {
            return failed(why, false);
        }
        let Order { subject, message, .. } = self.order;
        let mail = compose(app, subject, message, &self.report.name, self.format, bytes);
        let letter = Letter::try_from(mail)?;
        self.sender.turn().await;
        let _permit = app.mailing.acquire().await.map_err(|e| e.to_string())?;
        // From here on it may arrive, whatever happens to this server.
        let sql = "UPDATE deliveries SET status = 'sending', error = NULL
                   WHERE id = $1 AND status = 'waiting'";
        let claimed = sqlx::query(sql).bind(copy.id).execute(&app.db).await.map_err(shown)?;
        if claimed.rows_affected() == 0 {
            return Ok(Ok(()));
        }
        if let Err(failure) = self.sender.attempt(copy.id, &to, &letter).await {
            return Ok(Err(failure));
        }
        let sql = "UPDATE deliveries SET status = 'sent', finished_at = now() WHERE id = $1";
        sqlx::query(sql).bind(copy.id).execute(&app.db).await.map_err(shown)?;
        Ok(Ok(()))
    }
}

/// How the last send went for one person.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize, sqlx::FromRow)]
pub struct Delivery {
    id: Uuid,
    address: String,
    #[cfg_attr(feature = "types", ts(as = "Supplied"))]
    params: Db<Supplied>,
    #[cfg_attr(
        feature = "types",
        ts(type = "\"waiting\" | \"sending\" | \"sent\" | \"failed\" | \"unknown\"")
    )]
    status: String,
    error: Option<String>,
    finished_at: Option<DateTime<Utc>>,
}

/// People see the log of their own schedules, and admins see all.
async fn need_schedule(app: &App, user: &User, id: Uuid) -> ApiResult<()> {
    let sql = "SELECT id FROM schedules WHERE id = $1 AND (user_id = $2 OR $3)";
    sqlx::query(sql).bind(id).bind(user.id).bind(user.is_admin()).fetch_one(&app.db).await?;
    Ok(())
}

pub async fn deliveries(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Vec<Delivery>>> {
    need_schedule(&app, &user, id).await?;
    let sql = "SELECT * FROM deliveries WHERE schedule_id = $1 ORDER BY position";
    Ok(Json(sqlx::query_as(sql).bind(id).fetch_all(&app.db).await?))
}

/// Sends copies once more: one of them, or all that failed. Those that may have arrived are
/// only sent again when somebody asks for exactly that one.
pub async fn retry(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
    Json(only): Json<Option<Uuid>>,
) -> ApiResult<StatusCode> {
    schedules::settings(&app).await?;
    let sql = "SELECT id FROM schedules WHERE id = $1 AND user_id = $2";
    sqlx::query(sql).bind(id).bind(user.id).fetch_one(&app.db).await?;
    let mut tx = app.db.begin().await?;
    schedules::mark_running(&mut tx, id).await?;
    let sql = "UPDATE deliveries SET status = 'waiting', error = NULL, finished_at = NULL
               WHERE schedule_id = $1 AND CASE WHEN $2::uuid IS NULL THEN status = 'failed'
                   ELSE id = $2 AND status IN ('failed', 'unknown') END";
    let chosen = sqlx::query(sql).bind(id).bind(only).execute(&mut *tx).await?;
    if chosen.rows_affected() == 0 {
        return Err(ApiError::Conflict("there is nothing to send again".into()));
    }
    tx.commit().await?;
    tokio::spawn(schedules::work(app, id, true));
    Ok(StatusCode::NO_CONTENT)
}

/// Stops what was not sent yet, for when somebody notices a mistake in time.
pub async fn stop(
    State(app): State<Arc<App>>,
    user: User,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    need_schedule(&app, &user, id).await?;
    let sql = "UPDATE deliveries SET status = 'failed', error = 'it was stopped',
               finished_at = now() WHERE schedule_id = $1 AND status = 'waiting'";
    let stopped = sqlx::query(sql).bind(id).execute(&app.db).await?;
    if stopped.rows_affected() == 0 {
        return Err(ApiError::Conflict("there is nothing left to stop".into()));
    }
    Ok(StatusCode::NO_CONTENT)
}
