//! Expressions and scripts, run by a locked-down Rhai engine.

mod aggregate;
mod context;
mod functions;
mod scan;

pub(crate) use context::RowRef;
pub use context::{Context, DataSets, RowScope};
pub(crate) use scan::functions as function_texts;

use crate::control::{Control, Stop};
use crate::format::Locale;
use crate::value::{Column, DataTable, Value};
use chrono::{NaiveDate, NaiveDateTime};
use rhai::{
    AST, ASTNode, Array, Dynamic, Engine, EvalAltResult, ImmutableString, Map, OptimizationLevel,
    Position, Scope, Stmt,
};
use rust_decimal::Decimal;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

const MAX_OPERATIONS: u64 = 100_000_000;
const MAX_STRING: usize = 1_000_000;
const MAX_ARRAY: usize = 1_000_000;
const MAX_MAP: usize = 10_000;

/// How large the parts of a script may get.
#[derive(Clone, Copy, PartialEq)]
pub enum Room {
    Usual,
    /// For scripts that make a whole report, with its tables and embedded images.
    Report,
}

/// The scope variable that carries the [`Context`]. The space keeps scripts from naming it.
const CONTEXT: &str = " context";

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}{}", position_suffix(*line, *column))]
pub struct ExprError {
    pub message: String,
    /// One-based, or 0 when unknown.
    pub line: usize,
    pub column: usize,
}

fn position_suffix(line: usize, column: usize) -> String {
    if line == 0 { String::new() } else { format!(" (line {line}, column {column})") }
}

impl ExprError {
    pub fn new(message: impl Into<String>) -> Self {
        ExprError { message: message.into(), line: 0, column: 0 }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EvalError {
    /// The whole render must end.
    #[error(transparent)]
    Stop(#[from] Stop),
    /// Only this expression failed.
    #[error(transparent)]
    Expr(#[from] ExprError),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ParamValue {
    One(Value),
    Many(Vec<Value>),
}

/// Who a report is run for. Reports may decide by this what to show, so it must never come from
/// the person themselves.
#[derive(Clone, Debug, Default)]
pub struct Person {
    /// For people to read. Others can have the same one.
    pub name: String,
    pub username: String,
    pub groups: Vec<String>,
}

/// Someone in no group, whose username is also their name.
impl From<&str> for Person {
    fn from(name: &str) -> Self {
        Person { name: name.into(), username: name.into(), groups: Vec::new() }
    }
}

/// Facts about this run that expressions can read.
#[derive(Clone)]
pub struct RunInfo {
    pub report_name: String,
    pub user: Person,
    /// Wall-clock time in the report's time zone.
    pub run_at: NaiveDateTime,
    pub params: BTreeMap<String, ParamValue>,
}

#[derive(Debug)]
pub struct Expr {
    ast: AST,
    unit: u32,
    scanned: scan::Scanned,
}

impl Expr {
    /// Whether the result depends on rows.
    pub(crate) fn uses_data(&self) -> bool {
        self.scanned.uses_data
    }

    /// What to print while there are no rows. Names fields but does not give the formula away,
    /// because people who run a report may not be allowed to read it.
    pub(crate) fn stand_in(&self) -> String {
        match (&self.scanned.fields[..], &self.scanned.aggregate) {
            ([], Some(aggregate)) => format!("[{}]", aggregate.replace('_', " ")),
            ([], None) => "[…]".into(),
            (fields, _) => format!("[{}]", fields.join(", ")),
        }
    }

    /// Whether it is a sum or a count of rows, perhaps with a calculation after it. A text
    /// that only mentions one is not.
    pub(crate) fn is_total(&self) -> bool {
        let totals = ["sum", "avg", "count", "count_distinct", "running_sum"];
        let called = self.scanned.source.trim_start().strip_prefix(scan::PREFIX);
        called.and_then(|c| c.split('(').next()).is_some_and(|c| totals.contains(&c.trim_end()))
    }
}

/// Stands in for a value that is not known until the report runs, such as `[customer]`.
#[derive(Clone)]
pub(crate) struct Placeholder(pub ImmutableString);

/// Far more than anyone needs, and still little memory.
const MAX_COPIED: usize = 100_000;

pub struct Scripts {
    /// Expressions: has the aggregate syntax.
    expressions: Engine,
    /// Report functions and transforms: `count` and friends are ordinary names here.
    plain: Engine,
    functions: AST,
    names: HashSet<String>,
    /// How many functions were copied for expressions with functions of their own, like `|x| …`.
    copied: usize,
    info: Arc<RunInfo>,
    control: Arc<Control>,
    next_unit: u32,
}

#[derive(Clone)]
pub(crate) struct Params(pub Arc<RunInfo>);

/// What `outer` is where no other dataset surrounds the current one.
#[derive(Clone)]
struct NoOuter;

#[derive(Clone)]
struct Globals {
    info: Arc<RunInfo>,
    page: Option<(u32, u32)>,
}

impl Scripts {
    pub fn new(
        script: &str,
        info: RunInfo,
        locale: Locale,
        control: Arc<Control>,
        room: Room,
    ) -> Result<Self, ExprError> {
        let info = Arc::new(info);
        let plain = engine(&info, &locale, &control, room);
        let mut expressions = engine(&info, &locale, &control, room);
        aggregate::register(&mut expressions);
        // Only its functions are used. The top level of a report's design is run by `script`.
        let mut scope = Scope::new();
        if room == Room::Report {
            scope.push(crate::script::REPORT, ());
        }
        let script = plain.compile_with_scope(&scope, script).map_err(|e| parse_error(&e, None))?;
        let functions = script.clone_functions_only();
        let names = function_names(&functions);
        check_calls(&plain, &functions, &names, None)?;
        Ok(Scripts { expressions, plain, functions, names, copied: 0, info, control, next_unit: 0 })
    }

    pub fn info(&self) -> &RunInfo {
        &self.info
    }

    /// Compiles an expression, without its leading `=`.
    pub fn compile(&mut self, source: &str, allow_page: bool) -> Result<Expr, ExprError> {
        let scanned = scan::scan(source);
        if scanned.uses_page && !allow_page {
            return Err(ExprError::new(
                "globals.page and globals.total_pages work only in page headers and footers",
            ));
        }
        let mut scope = Scope::new();
        for name in ["fields", "outer", "params", "globals"] {
            scope.push(name, ());
        }
        let ast = self
            .expressions
            .compile_with_scope(&scope, &scanned.source)
            .map_err(|e| parse_error(&e, Some(&scanned)))?;
        check_calls(&self.plain, &ast, &self.names, Some(&scanned))?;
        if ast.has_functions() {
            self.copied += self.functions.iter_functions().count();
            if self.copied > MAX_COPIED {
                return Err(ExprError::new(
                    "too many expressions have functions like |x| …; use functions in the script of the \
                     report instead",
                ));
            }
        }
        self.next_unit += 1;
        Ok(Expr { ast: self.with_functions(ast), unit: self.next_unit, scanned })
    }

    /// Lets a script call the functions of the report. They are shared and not copied, because
    /// a report can have thousands of expressions, except if the script has functions too.
    fn with_functions(&self, ast: AST) -> AST {
        let mut all = self.functions.clone();
        all.combine(ast);
        all
    }

    pub fn eval(&self, expr: &Expr, context: &Context) -> Result<Value, EvalError> {
        match self.eval_many(expr, context)? {
            ParamValue::One(value) => Ok(value),
            ParamValue::Many(_) => {
                Err(ExprError::new("the result is a list, not a single value").into())
            }
        }
    }

    pub fn eval_many(&self, expr: &Expr, context: &Context) -> Result<ParamValue, EvalError> {
        let mut scope = Scope::new();
        let fields = context.current().map_or(Dynamic::UNIT, Dynamic::from);
        scope.push_dynamic("fields", fields);
        scope.push("outer", context.outer().map_or(Dynamic::from(NoOuter), Dynamic::from));
        scope.push("params", Params(self.info.clone()));
        scope.push("globals", Globals { info: self.info.clone(), page: context.page });
        scope.push(CONTEXT, Arc::new((expr.unit, context.clone())));
        let result = self
            .expressions
            .eval_ast_with_scope::<Dynamic>(&mut scope, &expr.ast)
            .map_err(|e| self.runtime_error(*e, Some(&expr.scanned)))?;
        if let Some(items) = result.read_lock::<Array>() {
            let items = items.iter().cloned().map(to_value).collect::<Result<_, _>>()?;
            return Ok(ParamValue::Many(items));
        }
        Ok(ParamValue::One(to_value(result)?))
    }

    /// Finds mistakes in a transform without having any rows.
    pub fn check_transform(&self, source: &str) -> Result<(), ExprError> {
        let mut scope = Scope::new();
        for name in ["rows", "params", "globals"] {
            scope.push(name, ());
        }
        self.parse_transform(&scope, source).map(|_| ())
    }

    fn parse_transform(&self, scope: &Scope, source: &str) -> Result<rhai::AST, ExprError> {
        let ast =
            self.plain.compile_with_scope(scope, source).map_err(|e| parse_error(&e, None))?;
        check_calls(&self.plain, &ast, &self.names, None)?;
        Ok(ast)
    }

    /// Runs a dataset transform: a script that sees `rows` and `params` and returns rows.
    pub fn transform(&self, source: &str, table: &DataTable) -> Result<DataTable, EvalError> {
        let mut scope = Scope::new();
        let rows: Array = table
            .rows()
            .iter()
            .map(|row| {
                let columns = table.columns().iter().map(|c| c.name.as_str().into());
                Dynamic::from_map(columns.zip(row.iter().map(to_dynamic)).collect::<Map>())
            })
            .collect();
        scope.push("rows", rows);
        scope.push("params", Params(self.info.clone()));
        scope.push("globals", Globals { info: self.info.clone(), page: None });
        let ast = self.parse_transform(&scope, source)?;
        let result = self
            .plain
            .eval_ast_with_scope::<Dynamic>(&mut scope, &self.with_functions(ast))
            .map_err(|e| self.runtime_error(*e, None))?;
        let rows = result
            .into_typed_array::<Map>()
            .map_err(|_| ExprError::new("the transform must return a list of rows"))?;
        Ok(table_from_maps(table.columns(), rows)?)
    }

    fn runtime_error(&self, error: EvalAltResult, scanned: Option<&scan::Scanned>) -> EvalError {
        runtime_error(&self.control, error, scanned)
    }
}

pub(crate) fn runtime_error(
    control: &Control,
    mut error: EvalAltResult,
    scanned: Option<&scan::Scanned>,
) -> EvalError {
    if let Err(stop) = control.check() {
        return stop.into();
    }
    // Blame the call in the expression rather than the inside of the function.
    while let EvalAltResult::ErrorInFunctionCall(_, _, inner, _) = error {
        error = *inner;
    }
    if matches!(error, EvalAltResult::ErrorTooManyOperations(..)) {
        return Stop::TooManySteps.into();
    }
    let position = error.take_position();
    let message = match error {
        EvalAltResult::ErrorRuntime(value, _) => value.to_string(),
        other => other.to_string(),
    };
    locate(message, position, scanned).into()
}

pub(crate) fn function_names(ast: &AST) -> HashSet<String> {
    ast.iter_functions().map(|f| f.name.to_owned()).collect()
}

/// Rhai looks functions up only when it calls them. A misspelled one should not wait for that.
pub(crate) fn check_calls(
    engine: &Engine,
    ast: &AST,
    functions: &HashSet<String>,
    scanned: Option<&scan::Scanned>,
) -> Result<(), ExprError> {
    // Every engine has the same functions built in.
    static BUILT_IN: OnceLock<HashSet<String>> = OnceLock::new();
    let built_in = BUILT_IN.get_or_init(|| {
        let mut names: HashSet<String> = engine
            .collect_fn_metadata(None, |f| Some(f.metadata.name.to_string()), true)
            .into_iter()
            .collect();
        // Part of the language rather than functions.
        let language = ["Fn", "call", "curry", "type_of", "is_def_fn", "is_def_var", "is_shared"];
        names.extend(language.map(String::from));
        names
    });
    // Only an object made by the script can bring methods of its own.
    let mut own_methods = false;
    ast.walk(&mut |path| {
        own_methods |= matches!(path.last(), Some(ASTNode::Expr(rhai::Expr::Map(..))));
        !own_methods
    });
    let mut unknown = None;
    ast.walk(&mut |path| {
        let (call, position) = match path.last() {
            Some(ASTNode::Expr(rhai::Expr::FnCall(call, position))) => (call, *position),
            Some(ASTNode::Stmt(Stmt::FnCall(call, position))) => (call, *position),
            Some(ASTNode::Expr(rhai::Expr::MethodCall(call, position))) if !own_methods => {
                (call, *position)
            }
            _ => return true,
        };
        let name = call.name.as_str();
        let known = call.is_operator_call() || built_in.contains(name) || functions.contains(name);
        if !known {
            unknown = Some(locate(format!("there is no function \"{name}\""), position, scanned));
        }
        known
    });
    unknown.map_or(Ok(()), Err)
}

pub(crate) fn parse_error(error: &rhai::ParseError, scanned: Option<&scan::Scanned>) -> ExprError {
    locate(error.err_type().to_string(), error.position(), scanned)
}

fn locate(message: String, position: Position, scanned: Option<&scan::Scanned>) -> ExprError {
    let line = position.line().unwrap_or(0);
    let column = position.position().unwrap_or(0);
    ExprError {
        message: message.replace(scan::PREFIX, ""),
        line,
        column: scanned.map_or(column, |s| s.original_column(line, column)),
    }
}

pub(crate) fn engine(
    info: &Arc<RunInfo>,
    locale: &Locale,
    control: &Arc<Control>,
    room: Room,
) -> Engine {
    let mut engine = Engine::new();
    // Overrides for nulls and division are ignored while the built-in fast paths are on.
    engine.set_fast_operators(false);
    engine.set_optimization_level(OptimizationLevel::Simple);
    engine.set_strict_variables(true);
    engine.disable_symbol("eval");
    engine.set_max_operations(MAX_OPERATIONS);
    engine.set_max_call_levels(32);
    let (times, depth, depth_in_functions) = match room {
        Room::Usual => (1, 64, 32),
        Room::Report => (10, 128, 128),
    };
    engine.set_max_expr_depths(depth, depth_in_functions);
    engine.set_max_string_size(MAX_STRING * times);
    engine.set_max_array_size(MAX_ARRAY);
    engine.set_max_map_size(MAX_MAP * times);
    engine.on_print(|_| {});
    engine.on_debug(|_, _, _| {});
    let progress = control.clone();
    engine.on_progress(move |operations| {
        (operations % 4096 == 0 && progress.check().is_err()).then_some(Dynamic::UNIT)
    });

    functions::register(&mut engine, info.run_at, locale.clone());
    crate::script::register(&mut engine);
    engine.register_type_with_name::<RowRef>("row").register_indexer_get(
        |row: &mut RowRef, name: ImmutableString| {
            let known = row.table.columns().iter().any(|c| c.name == name.as_str());
            if !known {
                return Err(failure(format!("there is no field \"{name}\"")));
            }
            let value = row.row.and_then(|r| row.table.get(r as usize, &name));
            Ok(value.map_or(Dynamic::UNIT, to_dynamic))
        },
    );
    engine.register_type_with_name::<NoOuter>("outer").register_indexer_get(
        |_: &mut NoOuter, _: ImmutableString| -> Result<Dynamic, Box<EvalAltResult>> {
            Err(failure("outer works only in a table inside a table of another dataset"))
        },
    );
    engine.register_type_with_name::<Params>("params").register_indexer_get(
        |params: &mut Params, name: ImmutableString| parameter(params, &name),
    );
    engine.register_type_with_name::<Globals>("globals").register_indexer_get(
        |globals: &mut Globals, name: ImmutableString| {
            Ok(match name.as_str() {
                "run_at" => Dynamic::from(globals.info.run_at),
                "report_name" => globals.info.report_name.clone().into(),
                "user" => globals.info.user.name.clone().into(),
                "username" => globals.info.user.username.clone().into(),
                "groups" => {
                    let groups = globals.info.user.groups.iter();
                    Dynamic::from_array(groups.map(|g| g.clone().into()).collect())
                }
                "page" | "total_pages" => {
                    let (page, total) =
                        globals.page.ok_or_else(|| failure("the page number is not known here"))?;
                    Dynamic::from_int(if name == "page" { page } else { total }.into())
                }
                _ => return Err(failure(format!("there is no global \"{name}\""))),
            })
        },
    );
    engine
}

pub(crate) fn parameter(params: &Params, name: &str) -> Result<Dynamic, Box<EvalAltResult>> {
    match params.0.params.get(name) {
        Some(ParamValue::One(value)) => Ok(to_dynamic(value)),
        Some(ParamValue::Many(values)) => {
            Ok(Dynamic::from_array(values.iter().map(to_dynamic).collect()))
        }
        None => Err(failure(format!("there is no parameter \"{name}\""))),
    }
}

pub(crate) fn failure(message: impl Into<String>) -> Box<EvalAltResult> {
    EvalAltResult::ErrorRuntime(message.into().into(), Position::NONE).into()
}

pub(crate) fn to_dynamic(value: &Value) -> Dynamic {
    match value {
        Value::Null => Dynamic::UNIT,
        Value::Bool(b) => Dynamic::from_bool(*b),
        Value::Int(i) => Dynamic::from_int(*i),
        Value::Decimal(d) => Dynamic::from_decimal(*d),
        Value::Date(d) => Dynamic::from(*d),
        Value::DateTime(t) => Dynamic::from(*t),
        Value::Text(t) => Dynamic::from(ImmutableString::from(t.as_ref())),
    }
}

pub(crate) fn to_value(value: Dynamic) -> Result<Value, ExprError> {
    let value = value.flatten();
    if value.is_unit() {
        return Ok(Value::Null);
    }
    if let Ok(b) = value.as_bool() {
        return Ok(Value::Bool(b));
    }
    if let Ok(i) = value.as_int() {
        return Ok(Value::Int(i));
    }
    if value.is_decimal() {
        return Ok(value.as_decimal().map_or(Value::Null, Value::Decimal));
    }
    if let Some(d) = value.read_lock::<NaiveDate>() {
        return Ok(Value::Date(*d));
    }
    if let Some(t) = value.read_lock::<NaiveDateTime>() {
        return Ok(Value::DateTime(*t));
    }
    if value.is_string() || value.is_char() {
        return Ok(Value::Text(value.to_string().into()));
    }
    if let Some(placeholder) = value.read_lock::<Placeholder>() {
        return Ok(Value::Text(placeholder.0.as_str().into()));
    }
    Err(ExprError::new(format!("a {} cannot be used as a value", value.type_name())))
}

/// Keeps the source's column order, then appends new columns alphabetically.
fn table_from_maps(source: &[Column], rows: Vec<Map>) -> Result<DataTable, ExprError> {
    use crate::model::DataType;
    let mut names: Vec<String> = source
        .iter()
        .filter(|c| rows.is_empty() || rows.iter().any(|r| r.contains_key(c.name.as_str())))
        .map(|c| c.name.clone())
        .collect();
    let mut known: HashMap<String, ()> = names.iter().map(|n| (n.clone(), ())).collect();
    let mut added = Vec::new();
    for key in rows.iter().flat_map(Map::keys) {
        if known.insert(key.to_string(), ()).is_none() {
            added.push(key.to_string());
        }
    }
    added.sort();
    names.append(&mut added);

    let mut values = Vec::with_capacity(rows.len());
    for mut row in rows {
        let cells = names
            .iter()
            .map(|n| row.remove(n.as_str()).map_or(Ok(Value::Null), to_value))
            .collect::<Result<Vec<_>, _>>()?;
        values.push(cells);
    }
    let columns = names
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            let first = values.iter().map(|r| &r[i]).find(|v| !v.is_null());
            let data_type = first.and_then(Value::data_type).unwrap_or_else(|| {
                source.iter().find(|c| c.name == name).map_or(DataType::Text, |c| c.data_type)
            });
            Column { name, data_type }
        })
        .collect();
    DataTable::new(columns, values).map_err(ExprError::new)
}

fn decimal_of(value: &Dynamic) -> Option<Decimal> {
    value.as_int().map(Decimal::from).or_else(|_| value.as_decimal()).ok()
}

#[cfg(test)]
mod tests;
