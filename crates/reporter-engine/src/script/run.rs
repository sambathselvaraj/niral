use super::rows::Data;
use super::{Draft, Handle, Phase, REPORT, empty_report, placeholder};
use crate::control::Control;
use crate::expr::{
    EvalError, ExprError, Params, Room, RunInfo, check_calls, engine, function_names,
    function_texts, parse_error, runtime_error,
};
use crate::format::Locale;
use crate::model::{LocaleSettings, Report};
use crate::value::DataTable;
use crate::{Person, Problem, RenderError};
use chrono::{DateTime, Utc};
use rhai::{AST, CallFnOptions, Dynamic, Engine, Scope};
use std::collections::{BTreeMap, HashSet};
use std::mem;
use std::sync::Arc;

const LAYOUT: &str = "layout";
pub(crate) const COMPONENT: &str = "Design script";

fn problem(e: ExprError) -> RenderError {
    let ExprError { message, line, column } = e;
    RenderError::Invalid(vec![Problem { component: COMPONENT.into(), message, line, column }])
}

fn failed(error: EvalError) -> RenderError {
    match error {
        EvalError::Stop(stop) => stop.into(),
        EvalError::Expr(e) => problem(e),
    }
}

fn parse(engine: &Engine, source: &str) -> Result<AST, RenderError> {
    let mut scope = Scope::new();
    scope.push(REPORT, ());
    let ast =
        engine.compile_with_scope(&scope, source).map_err(|e| problem(parse_error(&e, None)))?;
    check_calls(engine, &ast, &function_names(&ast), None).map_err(problem)?;
    if !ast.iter_functions().any(|f| f.name == LAYOUT && f.params.len() == 3) {
        let message = "the script needs a function fn layout(report, params, data) { … }";
        return Err(problem(ExprError::new(message)));
    }
    Ok(ast)
}

fn declaring_engine(
    name: &str,
    run_at: DateTime<Utc>,
    control: &Arc<Control>,
) -> Result<Engine, RenderError> {
    let locale = Locale::new(&LocaleSettings::default()).map_err(RenderError::Export)?;
    let info = RunInfo {
        report_name: name.into(),
        user: Person::default(),
        run_at: run_at.naive_utc(),
        params: BTreeMap::new(),
    };
    Ok(engine(&Arc::new(info), &locale, control, Room::Report))
}

/// Finds mistakes without running anything.
pub(crate) fn check(source: &str) -> Result<(), RenderError> {
    parse(&declaring_engine("", Utc::now(), &Arc::default())?, source).map(|_| ())
}

/// Runs the top level of a script and returns the settings, parameters and datasets it asks
/// for, together with the script itself.
pub(crate) fn declare(
    source: &str,
    name: &str,
    run_at: DateTime<Utc>,
    control: &Arc<Control>,
) -> Result<Report, RenderError> {
    let engine = declaring_engine(name, run_at, control)?;
    let ast = parse(&engine, source)?;
    let handle = Handle::new(empty_report(name), Phase::Declare);
    let mut scope = Scope::new();
    scope.push(REPORT, handle.clone());
    engine
        .run_ast_with_scope(&mut scope, &ast)
        .map_err(|e| failed(runtime_error(control, *e, None)))?;
    let mut report = finished(&handle);
    report.design = Some(source.into());
    Ok(report)
}

/// Fills the pages of a declared report by calling `layout`. To see them before there is any
/// data, `outline` has the names of the parameters that have no value either.
pub(crate) fn build(
    report: &Report,
    source: &str,
    info: RunInfo,
    locale: &Locale,
    tables: &[(String, Arc<DataTable>)],
    control: &Arc<Control>,
    outline: Option<HashSet<String>>,
) -> Result<Report, RenderError> {
    let info = Arc::new(info);
    let mut engine = engine(&info, locale, control, Room::Report);
    if let Some(missing) = outline {
        placeholder::register(&mut engine, missing);
    }
    let ast = parse(&engine, source)?;
    let mut start = report.clone();
    start.page_header = Default::default();
    start.body = Default::default();
    start.page_footer = Default::default();
    let handle = Handle::new(start, Phase::Layout);
    // The top level has done its work when the report was saved.
    let options = CallFnOptions::new().eval_ast(false);
    let arguments = (handle.clone(), Params(info), Data::new(tables));
    let _ = engine
        .call_fn_with_options::<Dynamic>(options, &mut Scope::new(), &ast, LAYOUT, arguments)
        .map_err(|e| failed(runtime_error(control, *e, None)))?;
    Ok(finished(&handle))
}

fn finished(handle: &Handle) -> Report {
    let Draft { report, .. } = &mut *handle.lock();
    mem::replace(report, empty_report(""))
}

/// Turns a filled report into one without a design script. Its expressions keep the functions.
pub(crate) fn plain(mut report: Report) -> Report {
    let source = report.design.take().unwrap_or_default();
    let mut kept: Vec<String> = Vec::new();
    for (name, text) in function_texts(&source).found {
        if name != LAYOUT {
            kept.push(text);
            continue;
        }
        let rest = source.split_once(&text).map_or("", |(_, after)| after);
        // What follows `layout` is as it was in the report script, remarks included.
        if !function_texts(rest).other_code {
            kept.push(rest.trim().to_owned());
            break;
        }
    }
    kept.retain(|text| !text.is_empty());
    report.script = kept.join("\n\n");
    report
}
