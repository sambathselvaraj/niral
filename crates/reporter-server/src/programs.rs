//! `/api/v1`: what other programs can do with an API key. Programs that people wrote depend on it,
//! so what is here must keep working. Everything else under `/api` belongs to the web app.

use crate::access::parse_id;
use crate::error::{ApiError, ApiResult};
use crate::keys::Caller;
use crate::links::{self, LinkForm, Made};
use crate::load::{Prompt, Supplied};
use crate::runs::{self, Order, Run};
use crate::{App, not_found};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use reporter_engine::OutputFormat;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use sqlx::types::Uuid;
use std::sync::Arc;

const MAX_BODY: usize = 1_000_000;

/// Says which run made a file, because only the run knows its warnings.
const RUN: HeaderName = HeaderName::from_static("niral-run");

pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/reports/{id}/parameters", get(parameters).post(parameters))
        .route("/reports/{id}/file", post(make_file))
        .route("/reports/{id}/runs", post(start))
        .route("/reports/{id}/links", post(make_link))
        .route("/runs/{id}", get(status))
        .route("/runs/{id}/cancel", post(cancel))
        .route("/runs/{id}/file", get(file))
        .route("/{*rest}", delete(not_found).get(not_found).post(not_found).put(not_found))
        .layer(DefaultBodyLimit::max(MAX_BODY))
}

/// A misspelt name is refused. Otherwise the report would quietly run with other values.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Form {
    params: Supplied,
    format: OutputFormat,
}

/// What a program knows already, for choices that depend on it.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Entered {
    params: Supplied,
}

fn read<T: DeserializeOwned>(body: &[u8]) -> ApiResult<T> {
    serde_json::from_slice(body)
        .map_err(|e| ApiError::Invalid(format!("the request cannot be read: {e}")))
}

async fn order(app: &App, caller: &Caller, id: &str, body: &[u8]) -> ApiResult<(Uuid, Order)> {
    let id = parse_id(id)?;
    caller.need_report(app, id).await?;
    let form = if body.is_empty() { Form::default() } else { read(body)? };
    let report = runs::published(app, &caller.user, id).await?;
    let Form { params, format } = form;
    runs::check_hidden(app, &caller.user, id, &report, &params).await?;
    Ok((id, Order { report, params, format, key: Some(caller.key), link: None }))
}

async fn parameters(
    State(app): State<Arc<App>>,
    caller: Caller,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<Json<Vec<Prompt>>> {
    let id = parse_id(&id)?;
    caller.need_report(&app, id).await?;
    let Entered { params } = if body.is_empty() { Entered::default() } else { read(&body)? };
    runs::prompts(app, &caller.user, id, params).await
}

/// Stops a run when the program that waits for it hangs up.
struct Waiting {
    app: Arc<App>,
    run: Uuid,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        // Does nothing to a run that has ended.
        self.app.active.cancel(self.run);
    }
}

/// Runs a report and answers with the file.
async fn make_file(
    State(app): State<Arc<App>>,
    caller: Caller,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    let (id, order) = order(&app, &caller, &id, &body).await?;
    let (run, ended) = runs::start(app.clone(), &caller.user, Some(id), order).await?;
    let waiting = Waiting { app: app.clone(), run };
    ended.await.map_err(|e| ApiError::Internal(format!("run {run} stopped: {e}")))?;
    drop(waiting);
    let mut answer = own(&app, &caller, run).await?.into_file(&app, false).await?;
    if let Ok(id) = HeaderValue::from_str(&run.to_string()) {
        answer.headers_mut().insert(RUN, id);
    }
    Ok(answer)
}

/// Starts a report, for programs that come back for the file.
async fn start(
    State(app): State<Arc<App>>,
    caller: Caller,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    let (id, order) = order(&app, &caller, &id, &body).await?;
    let (run, _) = runs::start(app.clone(), &caller.user, Some(id), order).await?;
    Ok((StatusCode::ACCEPTED, Json(own(&app, &caller, run).await?)).into_response())
}

/// Makes an address with which a website shows the report to one visitor.
async fn make_link(
    State(app): State<Arc<App>>,
    caller: Caller,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<Json<Made>> {
    let id = parse_id(&id)?;
    caller.need_report(&app, id).await?;
    let form: LinkForm = read(&body)?;
    links::create(app, &caller, id, form).await
}

/// Not the other runs of the owner, which can be of reports that the key may not run.
async fn own(app: &App, caller: &Caller, id: Uuid) -> ApiResult<Run> {
    let sql = "SELECT * FROM runs WHERE id = $1 AND key_id = $2 AND expires_at > now()";
    Ok(sqlx::query_as(sql).bind(id).bind(caller.key).fetch_one(&app.db).await?)
}

async fn status(
    State(app): State<Arc<App>>,
    caller: Caller,
    Path(id): Path<String>,
) -> ApiResult<Json<Run>> {
    own(&app, &caller, parse_id(&id)?).await.map(Json)
}

async fn cancel(
    State(app): State<Arc<App>>,
    caller: Caller,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let id = parse_id(&id)?;
    own(&app, &caller, id).await?;
    app.active.cancel(id);
    Ok(StatusCode::NO_CONTENT)
}

async fn file(
    State(app): State<Arc<App>>,
    caller: Caller,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    own(&app, &caller, parse_id(&id)?).await?.into_file(&app, false).await
}
