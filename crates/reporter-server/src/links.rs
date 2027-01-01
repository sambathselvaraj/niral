//! Reports on other websites. The server of a website asks for a link with its API key and puts it
//! into a frame. The visitor in front of it has no account here and may be anybody, so a link opens
//! one report, with the values that the website chose, for a short time.

use crate::auth::SESSION_HOURS;
use crate::copies::without_starts;
use crate::error::{ApiError, ApiResult};
use crate::keys::{Caller, bearer};
use crate::load::{Prompt, Supplied};
use crate::runs::{self, Entered, ForLink, Order, Run, RunForm};
use crate::{App, CONTENT_POLICY, crypto};
use axum::Json;
use axum::extract::{FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use reporter_engine::model::Parameter;
use reporter_engine::resolve_params;
use serde::{Deserialize, Serialize};
use sqlx::types::{Json as Db, Uuid};
use std::sync::Arc;

const MOST_MINUTES: i32 = 24 * 60;
/// Far more than people need. Only a mistake or an attack gets there.
const RUNS: i32 = 100;
/// Of one key, among those that still work.
const MOST_LINKS: i64 = 10_000;

/// A misspelt name is refused. Otherwise a visitor could see more than the website meant to show.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkForm {
    site: String,
    #[serde(default)]
    params: Supplied,
    #[serde(default)]
    ask: Vec<String>,
    #[serde(default = "an_hour")]
    minutes: i32,
    theme: Option<Theme>,
}

fn an_hour() -> i32 {
    60
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Theme {
    Light,
    Dark,
}

#[derive(Serialize)]
pub struct Made {
    url: String,
    expires_at: DateTime<Utc>,
    /// Parameters that were neither given nor asked for, so that nobody forgets one unnoticed.
    defaults: Vec<String>,
}

/// The part of an address that says which website it is. It ends up in a header, so nothing else
/// gets through.
fn origin(site: &str) -> ApiResult<String> {
    let wrong = || {
        ApiError::Invalid(
            "site must be the address of the website without a path, such as \
             https://portal.example.com"
                .into(),
        )
    };
    let site = site.strip_suffix('/').unwrap_or(site).to_ascii_lowercase();
    let (scheme, rest) = site.split_once("://").ok_or_else(wrong)?;
    let (host, port) = match rest.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (rest, None),
    };
    let label = |l: &str| {
        !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    let good = matches!(scheme, "https" | "http")
        && host.len() <= 253
        && host.split('.').all(label)
        && port.is_none_or(|p| {
            p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|p| p > 0)
        });
    if good { Ok(site) } else { Err(wrong()) }
}

pub async fn create(
    app: Arc<App>,
    caller: &Caller,
    report_id: Uuid,
    form: LinkForm,
) -> ApiResult<Json<Made>> {
    let site = origin(&form.site)?;
    if !(1..=MOST_MINUTES).contains(&form.minutes) {
        return Err(ApiError::Invalid(format!("a link can last 1 to {MOST_MINUTES} minutes")));
    }
    let mut report = runs::published(&app, &caller.user, report_id).await?;
    // An empty value means the default everywhere else. Here it is most likely a visitor about whom
    // the website does not know enough, and the default may show everything.
    if let Some((name, _)) = form.params.iter().find(|(_, v)| reporter_engine::is_blank(v)) {
        return Err(ApiError::Invalid(format!(
            "the value of \"{name}\" is empty; leave it out if you want the default"
        )));
    }
    for name in &form.ask {
        if form.params.contains_key(name) {
            let message = format!("\"{name}\" cannot be both in params and in ask");
            return Err(ApiError::Invalid(message));
        }
        match report.parameters.iter_mut().find(|p| p.name == *name) {
            Some(p) if p.hidden => {
                return Err(ApiError::Invalid(format!(
                    "\"{name}\" is hidden, so nobody can be asked"
                )));
            }
            // The visitor is not there yet.
            Some(p) => p.required = false,
            None => {
                let message = format!("the report has no parameter \"{name}\"");
                return Err(ApiError::Invalid(message));
            }
        }
    }
    runs::check_hidden(&app, &caller.user, report_id, &report, &form.params).await?;
    let all = runs::sees_hidden(&app, &caller.user, report_id).await?;
    let defaults = report.parameters.iter().filter(|p| all || !p.hidden).map(|p| &p.name);
    let defaults =
        defaults.filter(|n| !form.params.contains_key(*n) && !form.ask.contains(n)).cloned();
    let defaults = defaults.collect();
    // Whoever writes the website should hear about a wrong value, and not the visitor.
    let report = without_starts(&report);
    let (person, params) = (caller.user.person(&app).await?, form.params.clone());
    runs::examine(&app, move || resolve_params(&report, &params, &person, Utc::now()))
        .await?
        .map_err(ApiError::Problems)?;

    let sql = "SELECT count(*) FROM links WHERE key_id = $1 AND expires_at > now()";
    let links: i64 = sqlx::query_scalar(sql).bind(caller.key).fetch_one(&app.db).await?;
    if links >= MOST_LINKS {
        return Err(ApiError::TooMany(format!(
            "the key has {MOST_LINKS} links that still work; let them end sooner"
        )));
    }
    let (token, token_hash) = crypto::new_token().map_err(ApiError::Internal)?;
    let sql = "INSERT INTO links
            (key_id, report_id, token_hash, site, params, ask, runs_left, expires_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, now() + make_interval(mins => $8))
        RETURNING id, expires_at";
    let (id, expires_at): (Uuid, DateTime<Utc>) = sqlx::query_as(sql)
        .bind(caller.key)
        .bind(report_id)
        .bind(token_hash)
        .bind(site)
        .bind(Db(form.params))
        .bind(form.ask)
        .bind(RUNS)
        .bind(form.minutes)
        .fetch_one(&app.db)
        .await?;
    let theme = match form.theme {
        Some(Theme::Light) => "?theme=light",
        Some(Theme::Dark) => "?theme=dark",
        None => "",
    };
    // Browsers keep what is after the # to themselves, so the secret is in no log of a server.
    let url = format!("{}/embed/{id}{theme}#{token}", app.config.public_url);
    Ok(Json(Made { url, expires_at, defaults }))
}

/// The page in the frame. It is the only one that another website may show, and it knows nothing
/// about accounts.
pub async fn page(State(app): State<Arc<App>>, Path(id): Path<String>) -> ApiResult<Response> {
    let dir = app.config.web_dir.as_ref().ok_or(ApiError::NotFound)?;
    let site: Option<String> = match id.parse::<Uuid>() {
        // Also when it has expired, because the page then says so.
        Ok(id) => {
            let sql = "SELECT site FROM links WHERE id = $1";
            sqlx::query_scalar(sql).bind(id).fetch_optional(&app.db).await?
        }
        Err(_) => None,
    };
    let mut page = tokio::fs::read(dir.join("embed.html")).await?.into_response();
    let headers = page.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    if let Some(site) = site {
        let policy =
            CONTENT_POLICY.replace("frame-ancestors 'none'", &format!("frame-ancestors {site}"));
        let policy = HeaderValue::from_str(&policy).map_err(|e| ApiError::Internal(e.to_string()));
        headers.insert(header::CONTENT_SECURITY_POLICY, policy?);
    }
    Ok(page)
}

#[derive(sqlx::FromRow)]
struct Link {
    id: Uuid,
    report_id: Uuid,
    params: Db<Supplied>,
    ask: Vec<String>,
    expires_at: DateTime<Utc>,
    key_id: Uuid,
    user_id: Uuid,
    confirmed: bool,
}

/// Somebody with a link. Taking this as a handler argument is what requires one. A session does not
/// count, and everything that the key may do is looked up again.
pub struct Visitor {
    link: Link,
    caller: Caller,
}

impl FromRequestParts<Arc<App>> for Visitor {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> ApiResult<Self> {
        let token = bearer(&parts.headers).ok_or(ApiError::SignedOut)?;
        visitor(app, token).await.map_err(hide)
    }
}

async fn visitor(app: &App, token: &str) -> ApiResult<Visitor> {
    let sql = "SELECT l.id, report_id, params, ask, l.expires_at, key_id, user_id,
            coalesce(u.confirmed_at > now() - make_interval(hours => $2), false) AS confirmed
        FROM links l JOIN api_keys k ON k.id = key_id JOIN users u ON u.id = user_id
        WHERE l.token_hash = $1 AND l.expires_at > now() AND k.expires_at > now()";
    let link: Option<Link> = sqlx::query_as(sql)
        .bind(crypto::hash_token(token))
        .bind(SESSION_HOURS)
        .fetch_optional(&app.db)
        .await?;
    let link = link.ok_or(ApiError::SignedOut)?;
    let user = crate::auth::still_allowed(app, link.user_id, link.confirmed).await?;
    let caller = Caller { user, key: link.key_id };
    caller.need_report(app, link.report_id).await?;
    Ok(Visitor { link, caller })
}

/// Messages can name tables, servers and accounts, which are not for visitors.
fn hide(error: ApiError) -> ApiError {
    match error {
        ApiError::SignedOut
        | ApiError::NotFound
        | ApiError::TooMany(_)
        | ApiError::Conflict(_)
        | ApiError::Internal(_) => error,
        other => {
            let more = match &other {
                ApiError::Problems(problems) => format!(": {problems:?}"),
                _ => String::new(),
            };
            tracing::warn!("a report on another website could not be shown: {other}{more}");
            ApiError::Invalid("the report cannot be shown at the moment".into())
        }
    }
}

impl Visitor {
    fn may_choose(&self, params: &Supplied) -> ApiResult<()> {
        match params.keys().find(|name| !self.link.ask.contains(name)) {
            Some(name) => Err(ApiError::Invalid(format!("\"{name}\" cannot be chosen here"))),
            None => Ok(()),
        }
    }

    /// What to ask. Choices can depend on what the website decided, but only what the visitor may
    /// fill in gets out.
    async fn questions(&self, app: Arc<App>, entered: Supplied) -> ApiResult<Embedded> {
        let Visitor { link, caller } = self;
        let mut report = runs::published(&app, &caller.user, link.report_id).await?;
        let name = report.name.clone();
        let asked = |p: &Parameter| !p.hidden && link.ask.contains(&p.name);
        let Some(last) = report.parameters.iter().rposition(asked) else {
            return Ok(Embedded { name, prompts: Vec::new() });
        };
        report.parameters.truncate(last + 1);
        // Nobody chooses from these.
        report.parameters.iter_mut().filter(|p| !asked(p)).for_each(|p| p.options = None);
        let mut given = entered;
        given.extend(link.params.0.clone());
        let prompts = runs::loader(app, &caller.user, report).await?.prompts(given).await?;
        let prompts = Prompt::only(prompts, |p| !p.is_hidden() && p.is_one_of(&link.ask));
        Ok(Embedded { name, prompts })
    }

    async fn own(&self, app: &App, run: Uuid) -> ApiResult<Run> {
        let sql = "SELECT * FROM runs WHERE id = $1 AND link_id = $2 AND expires_at > now()";
        let run: Run = sqlx::query_as(sql).bind(run).bind(self.link.id).fetch_one(&app.db).await?;
        Ok(run.for_visitor(&self.link.ask))
    }
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Serialize)]
pub struct Embedded {
    name: String,
    /// Only those that the visitor may fill in.
    prompts: Vec<Prompt>,
}

pub async fn show(State(app): State<Arc<App>>, visitor: Visitor) -> ApiResult<Json<Embedded>> {
    visitor.questions(app, Supplied::new()).await.map(Json).map_err(hide)
}

/// The questions again after something was entered that choices depend on.
pub async fn prompts(
    State(app): State<Arc<App>>,
    visitor: Visitor,
    Json(form): Json<Entered>,
) -> ApiResult<Json<Vec<Prompt>>> {
    visitor.may_choose(&form.params)?;
    visitor.questions(app, form.params).await.map(|e| Json(e.prompts)).map_err(hide)
}

pub async fn run(
    State(app): State<Arc<App>>,
    visitor: Visitor,
    Json(form): Json<RunForm>,
) -> ApiResult<Json<Uuid>> {
    visitor.may_choose(&form.params)?;
    let Visitor { link, caller } = visitor;
    let report = runs::published(&app, &caller.user, link.report_id).await.map_err(hide)?;
    // It can have become hidden since the link was made.
    if let Some(p) = report.parameters.iter().find(|p| p.hidden && link.ask.contains(&p.name)) {
        return Err(ApiError::Invalid(format!("\"{}\" cannot be chosen here", p.name)));
    }
    // The owner of the key may no longer be allowed to set hidden ones.
    let fixed = &link.params.0;
    runs::check_hidden(&app, &caller.user, link.report_id, &report, fixed).await.map_err(hide)?;
    let mut params = form.params;
    params.extend(link.params.0);
    let sql = "UPDATE links SET runs_left = runs_left - 1 WHERE id = $1 AND runs_left > 0";
    let left = sqlx::query(sql).bind(link.id).execute(&app.db).await?;
    if left.rows_affected() == 0 {
        return Err(ApiError::TooMany("this was run too often; load the page again".into()));
    }
    let through = ForLink { id: link.id, until: link.expires_at };
    let order =
        Order { report, params, format: form.format, key: Some(caller.key), link: Some(through) };
    let started = runs::start(app, &caller.user, Some(link.report_id), order).await;
    started.map(|(run, _)| Json(run)).map_err(hide)
}

pub async fn status(
    State(app): State<Arc<App>>,
    visitor: Visitor,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Run>> {
    visitor.own(&app, id).await.map(Json)
}

pub async fn cancel(
    State(app): State<Arc<App>>,
    visitor: Visitor,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    visitor.own(&app, id).await?;
    app.active.cancel(id);
    Ok(StatusCode::NO_CONTENT)
}

pub async fn file(
    State(app): State<Arc<App>>,
    visitor: Visitor,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    visitor.own(&app, id).await?.into_file(&app, false).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_websites_get_into_the_header() {
        for (site, expected) in [
            ("https://portal.example.com", "https://portal.example.com"),
            ("https://Portal.Example.com/", "https://portal.example.com"),
            ("http://localhost:3000", "http://localhost:3000"),
            ("https://10.0.0.7:8443", "https://10.0.0.7:8443"),
        ] {
            assert_eq!(origin(site).unwrap(), expected);
        }
        for site in [
            "",
            "*",
            "https:",
            "https://",
            "https://*",
            "https://*.example.com",
            "portal.example.com",
            "ftp://example.com",
            "https://example.com/reports",
            "https://example.com//",
            "https://example.com?x",
            "https://me@example.com",
            "https://example.com:",
            "https://example.com:0",
            "https://example.com:+80",
            "https://example.com:99999",
            "https://example.com:80:80",
            "https://a..b",
            "https://example.com https://evil.example",
            "https://example.com;script-src",
            "https://example.com,x",
            "https://example.com\nx",
            "https://[::1]",
            "https://münchen.example",
        ] {
            assert!(origin(site).is_err(), "{site}");
        }
    }

    #[test]
    fn the_policy_can_be_opened_for_one_website() {
        assert!(CONTENT_POLICY.contains("frame-ancestors 'none'"));
    }
}
