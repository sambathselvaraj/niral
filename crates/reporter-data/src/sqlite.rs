use crate::sql::bind;
use crate::{DataError, Dialect, Limits, MAX_TEXT, Params, count_text};
use reporter_engine::model::DataType;
use reporter_engine::value::{DataTable, Value, parse_decimal};
use reporter_engine::{Control, ParamValue};
use rusqlite::config::DbConfig;
use rusqlite::hooks::{AuthAction, Authorization};
use rusqlite::limits::Limit;
use rusqlite::types::{ToSqlOutput, Value as SqlValue, ValueRef};
use rusqlite::{Connection, ErrorCode, OpenFlags};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

/// Functions that reach outside the database. They are absent from the bundled build, but
/// a database must not gain powers if that ever changes.
const FORBIDDEN: [&str; 5] = ["load_extension", "readfile", "writefile", "edit", "fts3_tokenizer"];

/// `describe` allows asking for the columns and links of tables. Queries do without.
fn open(
    path: &Path,
    control: Arc<Control>,
    limits: Limits,
    describe: bool,
) -> Result<Connection, DataError> {
    // No SQLITE_OPEN_URI: a path is only ever a path.
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let mut db = Connection::open_with_flags(path, flags)
        .map_err(|_| DataError::Connection("the database file cannot be opened".into()))?;
    let deadline = Instant::now() + limits.timeout;
    let locked = (|| {
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
        // Views and triggers in an uploaded file may not call functions with side effects.
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
        db.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
        db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 10_000_000)?;
        db.progress_handler(
            10_000,
            Some(move || control.check().is_err() || Instant::now() >= deadline),
        )?;
        db.authorizer(Some(move |context: rusqlite::hooks::AuthContext| match context.action {
            AuthAction::Select | AuthAction::Read { .. } | AuthAction::Recursive => {
                Authorization::Allow
            }
            AuthAction::Function { function_name }
                if !FORBIDDEN.iter().any(|f| f.eq_ignore_ascii_case(function_name)) =>
            {
                Authorization::Allow
            }
            AuthAction::Pragma { pragma_name: "table_xinfo" | "foreign_key_list", .. }
                if describe =>
            {
                Authorization::Allow
            }
            _ => Authorization::Deny,
        }))
    })();
    locked.map_err(|e: rusqlite::Error| DataError::Connection(e.to_string()))?;
    Ok(db)
}

/// Checks that a file is a readable database.
pub fn test(path: &Path) -> Result<(), DataError> {
    let db = open(path, Arc::default(), Limits::default(), false)?;
    db.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))
        .map_err(|_| DataError::Connection("the file is not a SQLite database".into()))
}

/// Runs one read-only statement. Blocks, so call it from a blocking thread.
pub fn query(
    path: &Path,
    sql: &str,
    params: &Params,
    limits: Limits,
    control: Arc<Control>,
) -> Result<DataTable, DataError> {
    run(path, sql, params, limits, control, false)
}

/// Like [`query`], for questions about the tables that Niral itself asks.
pub(crate) fn describe(path: &Path, sql: &str, params: &Params) -> Result<DataTable, DataError> {
    run(path, sql, params, crate::browse::LIMITS, Arc::default(), true)
}

fn run(
    path: &Path,
    sql: &str,
    params: &Params,
    limits: Limits,
    control: Arc<Control>,
    describe: bool,
) -> Result<DataTable, DataError> {
    let bound = bind(sql, params, Dialect::Sqlite)?;
    let db = open(path, control.clone(), limits, describe)?;
    let fail = |e: rusqlite::Error| match &e {
        _ if control.check() == Err(reporter_engine::Stop::Cancelled) => DataError::Cancelled,
        rusqlite::Error::SqliteFailure(f, _) if f.code == ErrorCode::OperationInterrupted => {
            DataError::TimedOut(limits.timeout)
        }
        rusqlite::Error::SqliteFailure(_, Some(message)) => DataError::Database(message.clone()),
        rusqlite::Error::SqlInputError { msg, .. } => DataError::Database(msg.clone()),
        _ => DataError::Database(e.to_string()),
    };
    let mut statement = db.prepare(&bound.sql).map_err(fail)?;
    let columns: Vec<_> = statement
        .columns()
        .map(|c| (c.name().to_owned(), c.decl_type().and_then(declared)))
        .collect();
    if columns.is_empty() || !statement.readonly() {
        return Err(DataError::Invalid("only SELECT queries are allowed".into()));
    }
    let values = bound.values.iter().map(|p| argument(&p.value));
    let mut cursor = statement.query(rusqlite::params_from_iter(values)).map_err(fail)?;
    let mut text_size = 0;
    let mut rows = Vec::new();
    while let Some(row) = cursor.next().map_err(fail)? {
        if rows.len() == limits.rows {
            return Err(DataError::TooManyRows(limits.rows));
        }
        let values = columns.iter().enumerate().map(|(i, (name, _))| {
            read(row.get_ref(i).map_err(fail)?).map_err(|message| {
                DataError::Invalid(format!("row {}, column \"{name}\": {message}", rows.len() + 1))
            })
        });
        let values = values.collect::<Result<Vec<_>, _>>()?;
        count_text(&mut text_size, &values, limits)?;
        rows.push(values);
    }
    DataTable::inferred(columns, rows).map_err(DataError::Invalid)
}

/// SQLite does not enforce column types, so this is only a hint.
pub(crate) fn declared(name: &str) -> Option<DataType> {
    let name = name.to_ascii_uppercase();
    let base = name.split('(').next().unwrap_or("").trim();
    Some(match base {
        "BOOLEAN" | "BOOL" => DataType::Boolean,
        "DATE" => DataType::Date,
        "DATETIME" | "TIMESTAMP" => DataType::DateTime,
        "DECIMAL" | "NUMERIC" | "REAL" | "DOUBLE" | "FLOAT" | "MONEY" => DataType::Decimal,
        _ => return None,
    })
}

fn read(value: ValueRef) -> Result<Value, String> {
    Ok(match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::Int(i),
        // The shortest text that identifies the float, so 0.1 stays 0.1.
        ValueRef::Real(f) => Value::Decimal(
            parse_decimal(&f.to_string())
                .ok_or_else(|| format!("{f} cannot be used in a report"))?,
        ),
        ValueRef::Text(t) if t.len() > MAX_TEXT => return Err("the text is too long".into()),
        ValueRef::Text(t) => {
            Value::Text(std::str::from_utf8(t).map_err(|_| "the text is not UTF-8")?.into())
        }
        ValueRef::Blob(_) => return Err("binary data cannot be used in a report".into()),
    })
}

fn argument(value: &ParamValue) -> ToSqlOutput<'static> {
    let one = |value: &Value| match value {
        Value::Null => SqlValue::Null,
        Value::Bool(b) => SqlValue::Integer((*b).into()),
        Value::Int(i) => SqlValue::Integer(*i),
        // SQLite has no decimal type; its numeric columns hold floats.
        Value::Decimal(d) => {
            d.to_string().parse().map_or_else(|_| SqlValue::Text(d.to_string()), SqlValue::Real)
        }
        other => SqlValue::Text(other.to_plain_text()),
    };
    ToSqlOutput::Owned(match value {
        ParamValue::One(value) => one(value),
        ParamValue::Many(values) => {
            let items = values.iter().map(|v| match one(v) {
                SqlValue::Integer(i) => i.into(),
                SqlValue::Real(f) => f.into(),
                SqlValue::Text(t) => t.into(),
                SqlValue::Null | SqlValue::Blob(_) => serde_json::Value::Null,
            });
            SqlValue::Text(serde_json::Value::Array(items.collect()).to_string())
        }
    })
}
