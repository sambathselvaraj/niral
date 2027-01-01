//! Turns a report definition and its data into a PDF. Does no I/O of its own.

mod barcode;
mod compile;
pub mod control;
pub mod display;
mod export;
mod expr;
pub mod format;
pub mod image;
mod layout;
pub mod model;
mod params;
pub mod pdf;
pub mod script;
pub mod text;
pub mod units;
pub mod value;

pub use compile::Problem;
pub use control::{Control, Stop};
pub use export::OutputFormat;
pub use expr::{ParamValue, Person};
pub use layout::{MAX_PAGES, Warning};
pub use params::{is_blank, resolve as resolve_params};

use chrono::{DateTime, Utc};
use display::DisplayList;
use expr::{Context, DataSets, EvalError, Room, RunInfo, Scripts};
use format::Locale;
use model::Report;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use text::{Fonts, Shaper};
use value::{DataTable, Value};

/// Everything a render needs besides the report itself.
pub struct Input<'a> {
    pub data: HashMap<String, DataTable>,
    pub params: BTreeMap<String, ParamValue>,
    /// Images by name.
    pub assets: HashMap<String, Arc<Vec<u8>>>,
    pub fonts: &'a Fonts,
    pub user: Person,
    pub run_at: DateTime<Utc>,
    pub control: Arc<Control>,
    /// Where to get the reports inside this one. Without it, showing one is an error.
    pub library: Option<Arc<dyn Library>>,
}

/// Gives a report the others that are shown inside it. It decides which ones, and which of their
/// parameters may be set.
pub trait Library: Send + Sync {
    /// Called while the pages are made, so it may block.
    fn open(
        &self,
        report: &str,
        params: BTreeMap<String, ParamValue>,
    ) -> Result<Opened, RenderError>;
}

/// A report with everything it needs, as in [`Input`].
pub struct Opened {
    pub report: Arc<Report>,
    pub data: HashMap<String, DataTable>,
    pub params: BTreeMap<String, ParamValue>,
    pub assets: HashMap<String, Arc<Vec<u8>>>,
    /// For the reports inside that one.
    pub library: Option<Arc<dyn Library>>,
}

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("the report has {} problem(s)", .0.len())]
    Invalid(Vec<Problem>),
    #[error(transparent)]
    Stopped(#[from] Stop),
    #[error("dataset \"{dataset}\": {message}")]
    Data { dataset: String, message: String },
    /// A report inside this one could not be shown.
    #[error("{component}: {message}")]
    Inner { component: String, message: String },
    #[error("the report is longer than {MAX_PAGES} pages")]
    TooLong,
    #[error("{0}")]
    Pdf(String),
    #[error("{0}")]
    Export(String),
}

#[derive(Debug)]
pub struct Rendered {
    pub pdf: Vec<u8>,
    pub pages: usize,
    pub warnings: Vec<Warning>,
}

/// Finds problems without needing any data. Runs no scripts.
pub fn check(report: &Report, fonts: &Fonts) -> Vec<Problem> {
    if let Some(Err(RenderError::Invalid(problems))) = report.design.as_deref().map(script::check) {
        return problems;
    }
    let started = start(report, BTreeMap::new(), Person::default(), Utc::now(), Arc::default());
    let result = started.and_then(|(mut scripts, _)| compile::compile(report, &mut scripts, fonts));
    result.err().unwrap_or_default()
}

/// Runs the top level of a design script. The result has the settings, parameters and
/// datasets it declares, and is what gets checked, saved and run.
pub fn declare(
    design: &str,
    name: &str,
    run_at: DateTime<Utc>,
    control: &Arc<Control>,
) -> Result<Report, RenderError> {
    script::declare(design, name, run_at, control)
}

/// The report that a design script makes from this data, without the script.
pub fn design(report: &Report, input: Input) -> Result<Report, RenderError> {
    let fonts = input.fonts;
    let report = evaluate(report, input, false, |_, report, _, _| Ok(report.clone()))?;
    let report = script::plain(report);
    // Its functions are on their own now.
    let problems = check(&report, fonts);
    if problems.is_empty() { Ok(report) } else { Err(RenderError::Invalid(problems)) }
}

pub fn render(report: &Report, input: Input) -> Result<Rendered, RenderError> {
    write_pdf(report, input, false)
}

/// The pages as they are designed, with the names of fields in place of data. Needs no data,
/// and shows no formulas, because not everybody who runs a report may read its definition.
pub fn outline(report: &Report, input: Input) -> Result<Rendered, RenderError> {
    write_pdf(report, input, true)
}

/// Like `outline`, without writing the PDF.
pub fn outline_layout(
    report: &Report,
    input: Input,
) -> Result<(DisplayList, Vec<Warning>), RenderError> {
    pages(report, input, true)
}

fn write_pdf(report: &Report, input: Input, outline: bool) -> Result<Rendered, RenderError> {
    let created = input.run_at;
    let (list, warnings) = pages(report, input, outline)?;
    let info = pdf::Info { title: &report.name, language: &report.locale.language, created };
    let pdf = pdf::write(&list, &info).map_err(RenderError::Pdf)?;
    Ok(Rendered { pdf, pages: list.pages.len(), warnings })
}

#[derive(Debug)]
pub struct Exported {
    pub bytes: Vec<u8>,
    /// Rows written, headings included.
    pub rows: usize,
    pub warnings: Vec<Warning>,
}

/// Writes the tables of a report, as the pages would show them, to a spreadsheet.
pub fn export(report: &Report, input: Input, as_csv: bool) -> Result<Exported, RenderError> {
    let (created, control) = (input.run_at, input.control.clone());
    let locale = Locale::new(&report.locale).map_err(RenderError::Export)?;
    let (sheets, mut warnings) =
        evaluate(report, input, false, |r, _, compiled, c| r.export(compiled, c))?;
    if sheets.is_empty() {
        return Err(RenderError::Export(
            "this report shows no table that could be exported".into(),
        ));
    }
    let rows = sheets.iter().map(|s| s.rows.len()).sum();
    let bytes = if as_csv {
        export::csv(&sheets, &control)?
    } else {
        let info = export::Info { title: &report.name, created, locale: &locale };
        export::xlsx(&sheets, &info, &control, &mut warnings)?
    };
    Ok(Exported { bytes, rows, warnings })
}

/// Runs everything except writing the PDF.
pub fn layout(report: &Report, input: Input) -> Result<(DisplayList, Vec<Warning>), RenderError> {
    pages(report, input, false)
}

fn pages(
    report: &Report,
    input: Input,
    outline: bool,
) -> Result<(DisplayList, Vec<Warning>), RenderError> {
    evaluate(report, input, outline, |renderer, report, compiled, context| {
        renderer.run(report, compiled, context)
    })
}

/// Gives required parameters without a value a stand-in, and returns their names.
fn fill_in(report: &Report, params: &mut BTreeMap<String, ParamValue>) -> HashSet<String> {
    let mut missing = HashSet::new();
    for p in report.parameters.iter().filter(|p| p.required) {
        let empty = match params.get(&p.name) {
            Some(ParamValue::One(value)) => value.is_null(),
            Some(ParamValue::Many(values)) => values.is_empty(),
            None => true,
        };
        if empty {
            let label = if p.label.is_empty() { &p.name } else { &p.label };
            let stand_in = Value::Text(format!("[{label}]").into());
            let value = match p.multi {
                true => ParamValue::Many(vec![stand_in]),
                false => ParamValue::One(stand_in),
            };
            params.insert(p.name.clone(), value);
            missing.insert(p.name.clone());
        }
    }
    missing
}

fn evaluate<T>(
    report: &Report,
    input: Input,
    outline: bool,
    work: impl FnOnce(
        layout::Renderer,
        &Report,
        &compile::CReport,
        &Context,
    ) -> Result<T, layout::LayoutError>,
) -> Result<T, RenderError> {
    let Input { data, params, assets, fonts, user, run_at, control, library } = input;
    let ready = Ready::new(report, data, params, user.clone(), run_at, fonts, &control, outline)?;
    let around = layout::Around {
        fonts,
        user: &user,
        run_at,
        library: library.as_deref(),
        depth: 0,
        control: &control,
    };
    let mut shaper = Shaper::new(fonts);
    let Ready { scripts, locale, built, compiled, context } = &ready;
    let renderer =
        layout::Renderer::new(scripts, locale, &control, &assets, &mut shaper, around, outline);
    work(renderer, built.as_ref().unwrap_or(report), compiled, context).map_err(|e| match e {
        layout::LayoutError::Stop(stop) => stop.into(),
        layout::LayoutError::TooLong => RenderError::TooLong,
        layout::LayoutError::TooManyCells => RenderError::Export(format!(
            "the tables have more than {} million cells; filter the data or use fewer columns",
            layout::MAX_CELLS / 1_000_000
        )),
        layout::LayoutError::Inner(e) => *e,
    })
}

/// A report whose data is in place and whose expressions are compiled.
pub(crate) struct Ready {
    scripts: Scripts,
    locale: Locale,
    /// What a design script made of it.
    built: Option<Report>,
    compiled: compile::CReport,
    context: Context,
}

impl Ready {
    #[allow(clippy::too_many_arguments)]
    fn new(
        report: &Report,
        mut data: HashMap<String, DataTable>,
        mut params: BTreeMap<String, ParamValue>,
        user: Person,
        run_at: DateTime<Utc>,
        fonts: &Fonts,
        control: &Arc<Control>,
        outline: bool,
    ) -> Result<Ready, RenderError> {
        let missing = outline.then(|| fill_in(report, &mut params));
        let (mut scripts, locale) =
            start(report, params, user, run_at, control.clone()).map_err(RenderError::Invalid)?;
        // A design script needs the data to make its pages. Otherwise problems are found first.
        let mut compiled = None;
        if report.design.is_none() {
            compiled =
                Some(compile::compile(report, &mut scripts, fonts).map_err(RenderError::Invalid)?);
        }

        let mut tables = Vec::with_capacity(report.datasets.len());
        for dataset in &report.datasets {
            if outline {
                // One row, so that everything which repeats is there once.
                let row =
                    DataTable::new(Vec::new(), vec![Vec::new()]).map_err(RenderError::Export)?;
                tables.push((dataset.name.clone(), Arc::new(row)));
                continue;
            }
            let fail =
                |message: String| RenderError::Data { dataset: dataset.name.clone(), message };
            let table =
                data.remove(&dataset.name).ok_or_else(|| fail("no data was loaded".into()))?;
            let table = shape(dataset, table, &scripts)?;
            tables.push((dataset.name.clone(), Arc::new(table)));
        }

        let mut built = None;
        if let Some(design) = &report.design {
            let info = scripts.info().clone();
            built = Some(script::build(report, design, info, &locale, &tables, control, missing)?);
        }
        let report = built.as_ref().unwrap_or(report);
        let compiled = match compiled {
            Some(compiled) => compiled,
            None => compile::compile(report, &mut scripts, fonts).map_err(RenderError::Invalid)?,
        };

        // Components outside a table read the first dataset.
        let main = report.datasets.first().map(|d| d.name.as_str());
        let context = Context::new(Arc::new(DataSets::new(tables)), main);
        Ok(Ready { scripts, locale, built, compiled, context })
    }
}

/// Applies a dataset's column types and transform, as a render would.
pub fn prepare_dataset(
    report: &Report,
    dataset: &model::Dataset,
    table: DataTable,
    params: BTreeMap<String, ParamValue>,
    user: Person,
    run_at: DateTime<Utc>,
    control: Arc<Control>,
) -> Result<DataTable, RenderError> {
    let (scripts, _) =
        start(report, params, user, run_at, control).map_err(RenderError::Invalid)?;
    shape(dataset, table, &scripts)
}

fn shape(
    dataset: &model::Dataset,
    table: DataTable,
    scripts: &Scripts,
) -> Result<DataTable, RenderError> {
    let fail = |message: String| RenderError::Data { dataset: dataset.name.clone(), message };
    let table = table.with_types(&dataset.column_types).map_err(fail)?;
    match dataset.transform.as_deref().filter(|t| !t.trim().is_empty()) {
        Some(transform) => scripts.transform(transform, &table).map_err(|e| match e {
            EvalError::Stop(stop) => stop.into(),
            EvalError::Expr(e) => fail(format!("transform: {e}")),
        }),
        None => Ok(table),
    }
}

fn start(
    report: &Report,
    params: BTreeMap<String, ParamValue>,
    user: Person,
    run_at: DateTime<Utc>,
    control: Arc<Control>,
) -> Result<(Scripts, Locale), Vec<Problem>> {
    let problem = |component: &str, message, line, column| {
        vec![Problem { component: component.into(), message, line, column }]
    };
    let locale = Locale::new(&report.locale).map_err(|m| problem("", m, 0, 0))?;
    let info = RunInfo {
        report_name: report.name.clone(),
        user,
        run_at: format::local(run_at, locale.time_zone),
        params,
    };
    // A design script brings its own functions.
    let (name, source, room) = match &report.design {
        Some(design) => (script::COMPONENT, design, Room::Report),
        None => ("Report script", &report.script, Room::Usual),
    };
    let scripts = Scripts::new(source, info, locale.clone(), control, room)
        .map_err(|e| problem(name, e.message, e.line, e.column))?;
    Ok((scripts, locale))
}
