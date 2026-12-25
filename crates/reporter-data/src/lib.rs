//! Loads report datasets from databases, uploaded files and hand-entered rows.

pub mod files;
pub mod postgres;
mod sql;
pub mod sqlite;

use reporter_engine::ParamValue;
use reporter_engine::model::{ColumnType, DataType, Report};
use reporter_engine::value::{DataTable, Value};
use std::collections::BTreeMap;
use std::time::Duration;

/// Messages are shown to report authors, so they never contain connection details.
#[derive(Debug, thiserror::Error)]
pub enum DataError {
    #[error("{0}")]
    Invalid(String),
    #[error("the database refused the query: {0}")]
    Database(String),
    #[error("could not connect to the database: {0}")]
    Connection(String),
    #[error("the query took longer than {} seconds", .0.as_secs())]
    TimedOut(Duration),
    #[error("the data has more than {0} rows; add a filter")]
    TooManyRows(usize),
    #[error("the data is too large; select fewer rows or columns")]
    TooLarge,
    #[error("the query was cancelled")]
    Cancelled,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub rows: usize,
    /// Total size of all text values in one dataset.
    pub text: usize,
    pub timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { rows: 100_000, text: 200_000_000, timeout: Duration::from_secs(60) }
    }
}

/// A parameter value with its declared type, which a null or an empty list would not reveal.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub data_type: DataType,
    pub value: ParamValue,
}

pub type Params = BTreeMap<String, Param>;

/// Pairs resolved values with the types the report declares.
pub fn params(report: &Report, values: &BTreeMap<String, ParamValue>) -> Params {
    let declared = report.parameters.iter();
    declared
        .filter_map(|p| {
            let value = values.get(&p.name)?.clone();
            Some((p.name.clone(), Param { data_type: p.data_type, value }))
        })
        .collect()
}

/// The largest single text value accepted from any source.
pub(crate) const MAX_TEXT: usize = 1_000_000;

/// Adds the text of one row to `total`.
pub(crate) fn count_text(
    total: &mut usize,
    row: &[Value],
    limits: Limits,
) -> Result<(), DataError> {
    *total += row.iter().map(|v| if let Value::Text(t) = v { t.len() } else { 0 }).sum::<usize>();
    if *total > limits.text { Err(DataError::TooLarge) } else { Ok(()) }
}

/// The parameters a PostgreSQL or SQLite query refers to, in order of appearance.
pub fn query_parameters(sql: &str, sqlite: bool) -> Vec<String> {
    let dialect = if sqlite { sql::Dialect::Sqlite } else { sql::Dialect::Postgres };
    sql::names(sql, dialect)
}

pub fn manual(
    columns: &[ColumnType],
    rows: &[Vec<serde_json::Value>],
) -> Result<DataTable, DataError> {
    let rows = rows
        .iter()
        .map(|r| r.iter().map(Value::from_json).collect::<Result<_, _>>())
        .collect::<Result<_, _>>()
        .map_err(DataError::Invalid)?;
    DataTable::typed(columns, rows).map_err(DataError::Invalid)
}
