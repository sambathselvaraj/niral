//! Loads the data and images a report refers to. Permissions were checked when the
//! definition was saved or submitted.

use crate::App;
use crate::access::{image_ids, parse_id, scripted_images};
use crate::connections::{self, Target};
use crate::error::{ApiError, ApiResult};
use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use reporter_data::files::FileKind;
use reporter_data::{
    DataError, Dialect, Limits, Params, files, mysql, postgres, sqlite, sqlserver,
};
use reporter_engine::model::{Dataset, DefaultFrom, Options, Parameter, Report, Source};
use reporter_engine::value::{DataTable, Value};
use reporter_engine::{
    Control, ParamValue, Person, Problem, RenderError, is_blank, resolve_params,
};
use serde::Serialize;
use sqlx::types::{Json, Uuid};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use tokio::sync::OwnedSemaphorePermit;

pub type Supplied = BTreeMap<String, serde_json::Value>;

/// One run of a report, from its parameters to its data.
#[derive(Clone)]
pub struct Loader {
    pub app: Arc<App>,
    pub report: Arc<Report>,
    pub user: Person,
    pub run_at: DateTime<Utc>,
    pub control: Arc<Control>,
    /// Held by blocking work too, so abandoned work still counts as a busy worker.
    pub permit: Arc<OwnedSemaphorePermit>,
    /// Whether datasets are changed by their scripts. Only somebody who may not see values gets
    /// them unchanged, because a script can turn values into the names of columns.
    pub scripts: bool,
}

impl From<RenderError> for ApiError {
    fn from(error: RenderError) -> Self {
        match error {
            RenderError::Invalid(problems) => ApiError::Problems(problems),
            RenderError::Pdf(message) => ApiError::Internal(message),
            other => ApiError::Invalid(other.to_string()),
        }
    }
}

/// A parameter as the person running the report sees it.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Debug, Serialize)]
pub struct Prompt {
    name: String,
    label: String,
    #[serde(rename = "type")]
    data_type: reporter_engine::model::DataType,
    multi: bool,
    required: bool,
    default: serde_json::Value,
    options: Option<Vec<PromptOption>>,
    /// The parameters that `options` and `default` depend on. Ask again when one of them changes.
    needs: Vec<String>,
    /// Listed only for people who can change the report. Nobody is asked for it.
    hidden: bool,
}

impl Prompt {
    /// Leaves out what the person does not see.
    pub fn only(prompts: Vec<Prompt>, shown: impl Fn(&Prompt) -> bool) -> Vec<Prompt> {
        let (mut prompts, rest): (Vec<_>, Vec<_>) = prompts.into_iter().partition(shown);
        for p in &mut prompts {
            p.needs.retain(|name| !rest.iter().any(|r| r.name == *name));
        }
        prompts
    }

    pub fn is_one_of(&self, names: &[String]) -> bool {
        names.contains(&self.name)
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden
    }
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Debug, Serialize)]
struct PromptOption {
    value: serde_json::Value,
    label: String,
}

impl Loader {
    /// Runs CPU-heavy or blocking work off the async threads.
    pub async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> ApiResult<T> {
        let permit = self.permit.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            work()
        })
        .await
        .map_err(|e| ApiError::Internal(format!("the work stopped unexpectedly: {e}")))
    }

    pub async fn resolve(&self, supplied: Supplied) -> ApiResult<BTreeMap<String, ParamValue>> {
        let supplied = self.started(supplied).await?;
        let values = self.unchecked(supplied).await?;
        self.check_choices(&values).await?;
        Ok(values)
    }

    /// Adds the values to start with that come from data, where nothing was entered.
    pub async fn started(&self, mut supplied: Supplied) -> ApiResult<Supplied> {
        for (at, p) in self.report.parameters.iter().enumerate() {
            let Some(from) = &p.default_from else { continue };
            if supplied.get(&p.name).is_some_and(|v| !is_blank(v)) {
                continue;
            }
            let before = &self.report.parameters[..at];
            let mut given = supplied.clone();
            given.retain(|name, _| before.iter().any(|p| p.name == *name));
            let known = self.relaxed(before, given).await?;
            if self.waits_for(at, &from.dataset, &known).await?.1 {
                continue;
            }
            if let Some(value) = self.start_of(p, from, &known).await? {
                supplied.insert(p.name.clone(), value);
            }
        }
        Ok(supplied)
    }

    /// The value to start with from a dataset. There is none without rows.
    async fn start_of(
        &self,
        p: &Parameter,
        from: &DefaultFrom,
        known: &BTreeMap<String, ParamValue>,
    ) -> ApiResult<Option<serde_json::Value>> {
        let found = self.column_pair(&from.dataset, &from.value, &from.value, known).await?;
        let mut values: Vec<serde_json::Value> = Vec::new();
        for (value, _) in found.into_iter().filter(|(v, _)| !v.is_null()) {
            let value = value.to_json();
            if !values.contains(&value) {
                values.push(value);
            }
            if !p.multi {
                break;
            }
        }
        Ok(match p.multi {
            true => (!values.is_empty()).then(|| values.into()),
            false => values.pop(),
        })
    }

    /// The parameters before one that a dataset for its choices uses, and whether one of them has
    /// no value yet but needs one.
    async fn waits_for(
        &self,
        at: usize,
        dataset: &str,
        known: &BTreeMap<String, ParamValue>,
    ) -> ApiResult<(Vec<String>, bool)> {
        let used = self.used_by(dataset).await?;
        let before = self.report.parameters[..at].iter();
        let used: Vec<_> =
            before.filter(|p| used.as_ref().is_none_or(|u| u.contains(&p.name))).collect();
        let waits = used.iter().any(|p| {
            p.required
                && match known.get(&p.name) {
                    Some(ParamValue::One(value)) => value.is_null(),
                    Some(ParamValue::Many(values)) => values.is_empty(),
                    None => true,
                }
        });
        Ok((used.into_iter().map(|p| p.name.clone()).collect(), waits))
    }

    /// The parameters that a dataset uses. `None` if only running it would tell.
    async fn used_by(&self, dataset: &str) -> ApiResult<Option<Vec<String>>> {
        let dataset = self.dataset(dataset)?;
        let mut all = Vec::new();
        let mut next = Some(dataset.clone());
        while let Some(dataset) = next.take() {
            if dataset.transform.is_some_and(|script| script.contains("params")) {
                return Ok(None);
            }
            match dataset.source {
                Some(Source::Shared { id }) => {
                    let sql = "SELECT definition FROM shared_datasets WHERE id = $1";
                    let shared: Option<Json<Dataset>> = sqlx::query_scalar(sql)
                        .bind(parse_id(&id)?)
                        .fetch_optional(&self.app.db)
                        .await?;
                    // One inside another is refused when it is read.
                    next = shared
                        .map(|Json(d)| d)
                        .filter(|d| !matches!(d.source, Some(Source::Shared { .. })));
                }
                Some(Source::Query { connection, sql }) if !connection.is_empty() => {
                    let target = connections::target(&self.app, parse_id(&connection)?).await?;
                    all.extend(reporter_data::query_parameters(&sql, target.dialect()));
                }
                Some(Source::Tables(query)) => {
                    all.extend(query.parameters().into_iter().map(str::to_owned));
                }
                _ => {}
            }
        }
        Ok(Some(all))
    }

    /// Resolves only some of the parameters, and none of them has to have a value.
    async fn relaxed(
        &self,
        parameters: &[Parameter],
        supplied: Supplied,
    ) -> ApiResult<BTreeMap<String, ParamValue>> {
        let mut report = (*self.report).clone();
        report.parameters = parameters.to_vec();
        report.parameters.iter_mut().for_each(|p| p.required = false);
        let (user, run_at) = (self.user.clone(), self.run_at);
        self.blocking(move || resolve_params(&report, &supplied, &user, run_at))
            .await?
            .map_err(ApiError::Problems)
    }

    /// Without telling whether a value is among choices that come from data.
    pub async fn unchecked(&self, supplied: Supplied) -> ApiResult<BTreeMap<String, ParamValue>> {
        let (report, user, run_at) = (self.report.clone(), self.user.clone(), self.run_at);
        self.blocking(move || resolve_params(&report, &supplied, &user, run_at))
            .await?
            .map_err(ApiError::Problems)
    }

    /// Values that must come from a dataset can only be checked once it is loaded.
    async fn check_choices(&self, values: &BTreeMap<String, ParamValue>) -> ApiResult<()> {
        let mut problems = Vec::new();
        // A dataset for choices can use only the parameters before.
        let mut before = BTreeMap::new();
        for p in &self.report.parameters {
            let known = before.clone();
            if let Some(value) = values.get(&p.name) {
                before.insert(p.name.clone(), value.clone());
            }
            let given: Vec<&Value> = match values.get(&p.name) {
                Some(ParamValue::One(value)) => vec![value],
                Some(ParamValue::Many(values)) => values.iter().collect(),
                None => vec![],
            };
            let given: Vec<_> = given.into_iter().filter(|v| !v.is_null()).collect();
            if given.is_empty() {
                continue;
            }
            let Some(choices) = self.choices(&p.options, &known).await? else { continue };
            let allowed: Vec<_> =
                choices.iter().filter_map(|(v, _)| v.convert(p.data_type)).collect();
            for value in given {
                if !allowed.contains(value) {
                    problems.push(Problem {
                        component: p.name.clone(),
                        message: format!("\"{}\" is not one of the choices", value.to_plain_text()),
                        line: 0,
                        column: 0,
                    });
                }
            }
        }
        if problems.is_empty() { Ok(()) } else { Err(ApiError::Problems(problems)) }
    }

    /// The rows of a pick list that comes from a dataset.
    async fn choices(
        &self,
        options: &Option<Options>,
        known: &BTreeMap<String, ParamValue>,
    ) -> ApiResult<Option<Vec<(Value, String)>>> {
        let Some(Options::Dataset { dataset, value, label }) = options else { return Ok(None) };
        self.column_pair(dataset, value, label, known).await.map(Some)
    }

    /// Two columns of a dataset, the second one as text.
    async fn column_pair(
        &self,
        dataset: &str,
        value: &str,
        label: &str,
        known: &BTreeMap<String, ParamValue>,
    ) -> ApiResult<Vec<(Value, String)>> {
        // Without its type, because the compiler gives up on futures that are nested too deeply.
        let table: Pin<Box<dyn Future<Output = _> + Send + '_>> =
            Box::pin(self.prepared(dataset, known));
        let table: DataTable = table.await?;
        let mut choices = Vec::with_capacity(table.rows().len());
        for row in 0..table.rows().len() {
            let cell = |column: &str| {
                table.get(row, column).ok_or_else(|| {
                    ApiError::Invalid(format!("dataset \"{dataset}\" has no column \"{column}\""))
                })
            };
            choices.push((cell(value)?.clone(), cell(label)?.to_plain_text()));
        }
        Ok(choices)
    }

    /// The parameters before anything is entered, so required values are not missed here.
    pub async fn defaults(&self) -> ApiResult<BTreeMap<String, ParamValue>> {
        self.relaxed(&self.report.parameters, Supplied::new()).await
    }

    /// What to ask before running the report. `given` is what has been entered so far, because
    /// choices can depend on it.
    pub async fn prompts(&self, mut given: Supplied) -> ApiResult<Vec<Prompt>> {
        let parameters = &self.report.parameters;
        given.retain(|name, v| !is_blank(v) && parameters.iter().any(|p| p.name == *name));
        let defaults = self.defaults().await?;
        // Somebody may still be typing, so a wrong value counts as none.
        let entered = match self.relaxed(parameters, given.clone()).await {
            Err(ApiError::Problems(problems)) => {
                given.retain(|name, _| !problems.iter().any(|p| p.component == *name));
                self.relaxed(parameters, given.clone()).await?
            }
            other => other?,
        };
        let mut known = BTreeMap::new();
        let mut prompts = Vec::new();
        for (at, p) in parameters.iter().enumerate() {
            let mut needs = Vec::new();
            let mut default = defaults.get(&p.name).cloned();
            if let Some(from) = &p.default_from {
                let (used, waits) = self.waits_for(at, &from.dataset, &known).await?;
                needs.extend(used);
                let start = match waits {
                    true => None,
                    false => self.start_of(p, from, &known).await?,
                };
                let start = start.map(|value| Supplied::from([(p.name.clone(), value)]));
                let value = self.relaxed(std::slice::from_ref(p), start.unwrap_or_default());
                default = value.await?.remove(&p.name);
            }
            let mut value = match given.contains_key(&p.name) {
                true => entered.get(&p.name).cloned(),
                false => default.clone(),
            };
            let options = match &p.options {
                Some(Options::List { items }) => Some(
                    items
                        .iter()
                        .map(|i| PromptOption { value: i.value.clone(), label: i.label.clone() })
                        .collect(),
                ),
                Some(Options::Dataset { dataset, .. }) => {
                    let (used, waits) = self.waits_for(at, dataset, &known).await?;
                    let choices = match waits {
                        true => Vec::new(),
                        false => self.choices(&p.options, &known).await?.unwrap_or_default(),
                    };
                    if !used.is_empty() {
                        // What was chosen from the list before is often not in the new one.
                        let listed: Vec<_> =
                            choices.iter().filter_map(|(v, _)| v.convert(p.data_type)).collect();
                        value = value.and_then(|v| among(v, &listed));
                        default = default.and_then(|v| among(v, &listed));
                        value = value.or_else(|| default.clone());
                    }
                    needs.extend(
                        used.into_iter().filter(|n| !needs.contains(n)).collect::<Vec<_>>(),
                    );
                    let options = choices.into_iter();
                    Some(
                        options
                            .map(|(value, label)| PromptOption { value: value.to_json(), label })
                            .collect(),
                    )
                }
                None => None,
            };
            let empty = match p.multi {
                true => ParamValue::Many(Vec::new()),
                false => ParamValue::One(Value::Null),
            };
            known.insert(p.name.clone(), value.unwrap_or(empty));
            prompts.push(Prompt {
                name: p.name.clone(),
                label: if p.label.is_empty() { p.name.clone() } else { p.label.clone() },
                data_type: p.data_type,
                multi: p.multi,
                required: p.required,
                default: match default {
                    Some(ParamValue::One(value)) => value.to_json(),
                    Some(ParamValue::Many(values)) => values.iter().map(Value::to_json).collect(),
                    None if p.multi => serde_json::Value::Array(Vec::new()),
                    None => serde_json::Value::Null,
                },
                options,
                needs,
                hidden: p.hidden,
            });
        }
        Ok(prompts)
    }

    fn dataset(&self, name: &str) -> ApiResult<&Dataset> {
        self.report
            .datasets
            .iter()
            .find(|d| d.name == name)
            .ok_or_else(|| ApiError::Invalid(format!("there is no dataset \"{name}\"")))
    }

    /// A dataset with its column types and transform applied.
    pub async fn prepared(
        &self,
        name: &str,
        params: &BTreeMap<String, ParamValue>,
    ) -> ApiResult<DataTable> {
        let dataset = self.dataset(name)?;
        let table = self.load(dataset, params).await?;
        self.shape(self.report.clone(), dataset.clone(), table, params).await
    }

    async fn shape(
        &self,
        report: Arc<Report>,
        mut dataset: Dataset,
        table: DataTable,
        params: &BTreeMap<String, ParamValue>,
    ) -> ApiResult<DataTable> {
        if !self.scripts {
            dataset.transform = None;
        }
        let (params, user, run_at) = (params.clone(), self.user.clone(), self.run_at);
        let control = self.control.clone();
        let shaped = self
            .blocking(move || {
                reporter_engine::prepare_dataset(
                    &report, &dataset, table, params, user, run_at, control,
                )
            })
            .await?;
        Ok(shaped?)
    }

    pub async fn load_all(
        &self,
        params: &BTreeMap<String, ParamValue>,
    ) -> ApiResult<HashMap<String, DataTable>> {
        let mut data = HashMap::new();
        for dataset in &self.report.datasets {
            data.insert(dataset.name.clone(), self.load(dataset, params).await?);
        }
        Ok(data)
    }

    /// Everything except the dataset's own column types and transform.
    async fn load(
        &self,
        dataset: &Dataset,
        params: &BTreeMap<String, ParamValue>,
    ) -> ApiResult<DataTable> {
        let name = |e: ApiError| match e {
            ApiError::Invalid(m) => ApiError::Invalid(format!("dataset \"{}\": {m}", dataset.name)),
            other => other,
        };
        let Some(Source::Shared { id }) = &dataset.source else {
            return self.read(&dataset.source, params).await.map_err(name);
        };
        let shared: Option<Json<Dataset>> =
            sqlx::query_scalar("SELECT definition FROM shared_datasets WHERE id = $1")
                .bind(parse_id(id)?)
                .fetch_optional(&self.app.db)
                .await?;
        let Some(Json(shared)) = shared else {
            return Err(name(ApiError::Invalid("the shared dataset no longer exists".into())));
        };
        let table = self.read(&shared.source, params).await.map_err(name)?;
        // A shared dataset must mean the same everywhere, so it cannot see report scripts.
        let mut plain = (*self.report).clone();
        plain.script = String::new();
        plain.design = None;
        self.shape(Arc::new(plain), shared, table, params).await
    }

    async fn read(
        &self,
        source: &Option<Source>,
        params: &BTreeMap<String, ParamValue>,
    ) -> ApiResult<DataTable> {
        let limits = self.limits();
        let params = reporter_data::params(&self.report, params);
        match source {
            None => Err(ApiError::Invalid("no source has been chosen".into())),
            Some(Source::Shared { .. }) => {
                Err(ApiError::Invalid("a shared dataset cannot use another one".into()))
            }
            Some(Source::Manual { columns, rows }) => Ok(reporter_data::manual(columns, rows)?),
            Some(Source::Query { connection, sql }) => {
                self.query(connection, params, |_, params, _| Ok((sql.clone(), params))).await
            }
            Some(Source::Tables(query)) => {
                let build = |dialect, params: Params, zone| {
                    reporter_data::build(query, &params, dialect, zone)
                };
                self.query(&query.connection, params, build).await
            }
            Some(Source::File { id, sheet, path }) => {
                let id = parse_id(id)?;
                let kind: Option<String> =
                    sqlx::query_scalar("SELECT kind FROM files WHERE id = $1")
                        .bind(id)
                        .fetch_optional(&self.app.db)
                        .await?;
                let kind = match kind.as_deref() {
                    Some("csv") => FileKind::Csv,
                    Some("xlsx") => FileKind::Xlsx,
                    Some("json") => FileKind::Json,
                    Some(_) => return Err(ApiError::Invalid("the file does not hold rows".into())),
                    None => return Err(ApiError::Invalid("the file no longer exists".into())),
                };
                let bytes = tokio::fs::read(file_path(&self.app, id)).await?;
                let (sheet, path) = (sheet.clone(), path.clone());
                let read =
                    move || files::read(kind, &bytes, sheet.as_deref(), path.as_deref(), limits);
                Ok(self.blocking(read).await??)
            }
        }
    }

    fn limits(&self) -> Limits {
        Limits {
            rows: self.app.config.max_rows,
            timeout: self.app.config.run_timeout,
            ..Limits::default()
        }
    }

    /// `write` gives the SQL and its parameters, once the kind of database is known.
    async fn query(
        &self,
        connection: &str,
        params: Params,
        write: impl FnOnce(Dialect, Params, Tz) -> Result<(String, Params), DataError>,
    ) -> ApiResult<DataTable> {
        if connection.is_empty() {
            return Err(ApiError::Invalid("no connection has been chosen".into()));
        }
        let limits = self.limits();
        let zone = &self.report.locale.time_zone;
        let zone = todays_name(zone);
        let zone: Tz = zone
            .parse()
            .map_err(|_| ApiError::Invalid(format!("\"{zone}\" is not a time zone")))?;
        match connections::target(&self.app, parse_id(connection)?).await? {
            Target::Postgres { settings, password } => {
                let (sql, params) = write(Dialect::Postgres, params, zone)?;
                Ok(postgres::query(&settings, &password, &sql, &params, limits, zone).await?)
            }
            Target::Mysql { settings, password } => {
                let (sql, params) = write(Dialect::Mysql, params, zone)?;
                Ok(mysql::query(&settings, &password, &sql, &params, limits, zone).await?)
            }
            Target::Sqlserver { settings, password } => {
                let (sql, params) = write(Dialect::Sqlserver, params, zone)?;
                Ok(sqlserver::query(&settings, &password, &sql, &params, limits, zone).await?)
            }
            Target::Sqlite(path) => {
                let (sql, params) = write(Dialect::Sqlite, params, zone)?;
                let control = self.control.clone();
                let query = move || sqlite::query(&path, &sql, &params, limits, control);
                Ok(self.blocking(query).await??)
            }
        }
    }

    pub async fn images(&self) -> ApiResult<HashMap<String, Arc<Vec<u8>>>> {
        let mut images = HashMap::new();
        let mut ids: Vec<&str> =
            self.report.image_sources().into_iter().flat_map(image_ids).collect();
        if let Some(design) = &self.report.design {
            ids.extend(scripted_images(&self.app, image_ids(design)).await?);
        }
        for id in ids {
            // A missing image is reported by the engine, next to where it is used.
            if let Ok(bytes) = tokio::fs::read(file_path(&self.app, parse_id(id)?)).await {
                images.insert(id.to_owned(), Arc::new(bytes));
            }
        }
        Ok(images)
    }
}

/// What is left of a value when only these can be chosen.
fn among(value: ParamValue, listed: &[Value]) -> Option<ParamValue> {
    match value {
        ParamValue::One(value) => listed.contains(&value).then_some(ParamValue::One(value)),
        ParamValue::Many(mut values) => {
            values.retain(|v| listed.contains(v));
            (!values.is_empty()).then_some(ParamValue::Many(values))
        }
    }
}

pub fn file_path(app: &App, id: Uuid) -> PathBuf {
    app.config.data_dir.join("files").join(id.to_string())
}

/// Browsers still use the old names of some time zones, which many databases no longer know.
fn todays_name(zone: &str) -> &str {
    match zone {
        "Africa/Asmera" => "Africa/Asmara",
        "America/Buenos_Aires" => "America/Argentina/Buenos_Aires",
        "America/Catamarca" => "America/Argentina/Catamarca",
        "America/Coral_Harbour" => "America/Atikokan",
        "America/Cordoba" => "America/Argentina/Cordoba",
        "America/Godthab" => "America/Nuuk",
        "America/Indianapolis" => "America/Indiana/Indianapolis",
        "America/Jujuy" => "America/Argentina/Jujuy",
        "America/Louisville" => "America/Kentucky/Louisville",
        "America/Mendoza" => "America/Argentina/Mendoza",
        "Asia/Calcutta" => "Asia/Kolkata",
        "Asia/Katmandu" => "Asia/Kathmandu",
        "Asia/Rangoon" => "Asia/Yangon",
        "Asia/Saigon" => "Asia/Ho_Chi_Minh",
        "Atlantic/Faeroe" => "Atlantic/Faroe",
        "Europe/Kiev" => "Europe/Kyiv",
        "Pacific/Enderbury" => "Pacific/Kanton",
        "Pacific/Ponape" => "Pacific/Pohnpei",
        "Pacific/Truk" => "Pacific/Chuuk",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_names_of_time_zones() {
        for old in ["Asia/Calcutta", "Europe/Kiev", "America/Godthab", "Pacific/Enderbury"] {
            let new = todays_name(old);
            assert!(new != old && new.parse::<chrono_tz::Tz>().is_ok(), "{old}: {new}");
        }
        assert_eq!(todays_name("Asia/Tokyo"), "Asia/Tokyo");
    }
}
