//! The reports that are shown inside another one. They are loaded while its pages are made.

use crate::access::{image_ids, parse_id};
use crate::content::stored_report;
use crate::error::{ApiError, ApiResult};
use crate::load::{Loader, Supplied};
use crate::runs::SERVER_FAULT;
use reporter_engine::model::Report;
use reporter_engine::value::Value;
use reporter_engine::{Library, Opened, ParamValue, RenderError};
use sqlx::types::Uuid;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::runtime::Handle;

/// How soon it notices that nobody waits for the report any more.
const NOTICE: Duration = Duration::from_millis(200);

/// Opens the reports that are named in the saved definition of one report, for whoever runs it.
pub struct Shelf {
    loader: Loader,
    runtime: Handle,
    known: Known,
}

/// The reports that were opened in this run, so that the same version is used everywhere.
type Known = Arc<Mutex<HashMap<Uuid, Arc<Report>>>>;

impl Shelf {
    /// Permissions were checked when the report was saved or submitted.
    pub fn of(loader: &Loader) -> Arc<dyn Library> {
        Self::with(loader.clone(), Handle::current(), Known::default())
    }

    fn with(loader: Loader, runtime: Handle, known: Known) -> Arc<dyn Library> {
        Arc::new(Shelf { loader, runtime, known })
    }

    async fn published(&self, id: Uuid) -> ApiResult<Arc<Report>> {
        let known = || self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(report) = known().get(&id) {
            return Ok(report.clone());
        }
        let app = &self.loader.app;
        let sql = "SELECT name, published_version FROM reports WHERE id = $1";
        let found: Option<(String, Option<i32>)> =
            sqlx::query_as(sql).bind(id).fetch_optional(&app.db).await?;
        let (name, version) =
            found.ok_or_else(|| ApiError::Invalid("the report no longer exists".into()))?;
        let version = version
            .ok_or_else(|| ApiError::Invalid(format!("the report \"{name}\" is not published")))?;
        let report = Arc::new(stored_report(app, id, version).await?);
        known().insert(id, report.clone());
        Ok(report)
    }

    async fn load(&self, id: &str, given: BTreeMap<String, ParamValue>) -> ApiResult<Opened> {
        let id = parse_id(id)?;
        if !mentioned(&self.loader.report).contains(&id) {
            return Err(ApiError::Invalid(
                "a script can only show reports whose id is written in it".into(),
            ));
        }
        let mut report = (*self.published(id).await?).clone();
        let may_set_hidden = self.loader.report.trusted.iter().any(|t| t.parse() == Ok(id));
        let supplied = supplied(&mut report, given, may_set_hidden)?;
        let loader = Loader { report: Arc::new(report), ..self.loader.clone() };
        let params = loader.resolve(supplied).await?;
        Ok(Opened {
            data: loader.load_all(&params).await?,
            params,
            assets: loader.images().await?,
            report: loader.report.clone(),
            library: Some(Self::with(loader, self.runtime.clone(), self.known.clone())),
        })
    }
}

/// The reports that a definition shows. A design script can show those whose id is written in it,
/// but none that it puts together while it runs.
pub fn mentioned(report: &Report) -> Vec<Uuid> {
    let shown = report.subreports().into_iter().filter_map(|s| s.report.parse().ok());
    let scripted = report.design.iter().flat_map(|design| image_ids(design));
    shown.chain(scripted.filter_map(|id| id.parse().ok())).collect()
}

/// The values for the parameters of a report, by the names that it uses for them.
fn supplied(
    report: &mut Report,
    given: BTreeMap<String, ParamValue>,
    may_set_hidden: bool,
) -> ApiResult<Supplied> {
    let mut supplied = Supplied::new();
    for (name, value) in given {
        // The same as in Reporting Services, where many of these come from.
        let same = |p: &&mut reporter_engine::model::Parameter| {
            p.name == name || p.name.eq_ignore_ascii_case(&name)
        };
        let Some(p) = report.parameters.iter_mut().find(same) else {
            return Err(ApiError::Invalid(format!("the report has no parameter \"{name}\"")));
        };
        if p.hidden && !may_set_hidden {
            return Err(ApiError::Invalid(format!(
                "the parameter \"{}\" is hidden, and only somebody who can change that report may \
                 set it",
                p.name
            )));
        }
        // An empty value means just that. The report's own could show more than was intended.
        (p.default, p.default_from) = (None, None);
        let value = match value {
            ParamValue::One(value) => value.to_json(),
            ParamValue::Many(values) => values.iter().map(Value::to_json).collect(),
        };
        supplied.insert(p.name.clone(), value);
    }
    Ok(supplied)
}

impl Library for Shelf {
    fn open(
        &self,
        report: &str,
        params: BTreeMap<String, ParamValue>,
    ) -> Result<Opened, RenderError> {
        let stopped = async {
            loop {
                tokio::time::sleep(NOTICE).await;
                if let Err(stop) = self.loader.control.check() {
                    return stop;
                }
            }
        };
        // This is called on a thread for blocking work.
        let loaded = self.runtime.block_on(async {
            tokio::select! {
                loaded = self.load(report, params) => loaded,
                stop = stopped => return Err(RenderError::Stopped(stop)),
            }
            .map_err(|e| match e {
                ApiError::Problems(problems) => RenderError::Invalid(problems),
                ApiError::Internal(message) => {
                    tracing::error!("a report inside another one: {message}");
                    RenderError::Export(SERVER_FAULT.into())
                }
                other => RenderError::Export(other.to_string()),
            })
        })?;
        Ok(loaded)
    }
}
