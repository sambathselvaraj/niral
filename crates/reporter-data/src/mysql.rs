//! MySQL and MariaDB.

use crate::read::{describe, exact, float, text};
use crate::sql::bind_each;
use crate::{CONNECT_TIMEOUT, DataError, Dialect, Limits, Params, Server, Tls, count_text};
use chrono::{NaiveDate, NaiveDateTime, Offset, TimeZone};
use chrono_tz::Tz;
use futures_util::TryStreamExt;
use reporter_engine::model::DataType;
use reporter_engine::value::{Column, DataTable, Value};
use rust_decimal::Decimal;
use sqlx::mysql::types::MySqlTime;
use sqlx::mysql::{
    MySqlArguments, MySqlColumn, MySqlConnectOptions, MySqlConnection, MySqlDatabaseError,
    MySqlRow, MySqlSslMode, MySqlTypeInfo,
};
use sqlx::{
    Arguments, AssertSqlSafe, Column as _, ConnectOptions, Connection, Decode, Executor, MySql,
    Row, SqlSafeStr, Statement, Type, TypeInfo, ValueRef,
};

async fn connect(server: &Server, password: &str) -> Result<MySqlConnection, DataError> {
    let options = MySqlConnectOptions::new()
        .host(&server.host)
        .port(server.port)
        .database(&server.database)
        .username(&server.user)
        .password(password)
        // Queries should mean the same here as in the author's own tools.
        .pipes_as_concat(false)
        .no_engine_substitution(false)
        .ssl_mode(match server.tls {
            Tls::Prefer => MySqlSslMode::Preferred,
            Tls::Require => MySqlSslMode::Required,
            Tls::Verify => MySqlSslMode::VerifyIdentity,
            Tls::Disable => MySqlSslMode::Disabled,
        })
        .disable_statement_logging();
    match tokio::time::timeout(CONNECT_TIMEOUT, options.connect()).await {
        Ok(Ok(connection)) => Ok(connection),
        Ok(Err(e)) => Err(DataError::Connection(describe(&e))),
        Err(_) => Err(DataError::Connection("the server did not answer".into())),
    }
}

/// Checks that a connection works.
pub async fn test(server: &Server, password: &str) -> Result<(), DataError> {
    let mut connection = connect(server, password).await?;
    connection.ping().await.map_err(|e| DataError::Connection(describe(&e)))?;
    // The check is done; a failure to say goodbye does not matter.
    let _ = connection.close().await;
    Ok(())
}

/// Runs one read-only statement.
pub async fn query(
    server: &Server,
    password: &str,
    sql: &str,
    params: &Params,
    limits: Limits,
    time_zone: Tz,
) -> Result<DataTable, DataError> {
    let bound = bind_each(sql, params, Dialect::Mysql)?;
    let has_dates =
        bound.values.iter().any(|(t, _)| matches!(t, DataType::Date | DataType::DateTime));
    let mut arguments = MySqlArguments::default();
    for (data_type, value) in bound.values {
        add_argument(&mut arguments, data_type, value)?;
    }
    let work = async {
        let mut connection = connect(server, password).await?;
        prepare_session(&mut connection, limits).await.map_err(|e| database_error(&e, limits))?;
        let is_local = use_time_zone(&mut connection, time_zone).await;
        if !is_local && has_dates {
            return Err(DataError::Invalid(format!(
                "the database server does not know the time zone {time_zone}, so filtering by \
                 date could find the wrong rows; load its time zone tables with \
                 mysql_tzinfo_to_sql, or set the report's time zone to UTC"
            )));
        }
        let from_utc = (!is_local).then_some(time_zone);
        let table = run(&mut connection, bound.sql, arguments, limits, from_utc).await?;
        let _ = connection.close().await;
        Ok(table)
    };
    tokio::time::timeout(limits.timeout + CONNECT_TIMEOUT, work)
        .await
        .map_err(|_| DataError::TimedOut(limits.timeout))?
}

/// The database role is the real boundary. This stops accidents and endless queries.
async fn prepare_session(
    connection: &mut MySqlConnection,
    limits: Limits,
) -> Result<(), sqlx::Error> {
    let (mode, version, switches): (String, String, String) = sqlx::query_as(
        "SELECT CAST(@@sql_mode AS CHAR), CAST(VERSION() AS CHAR), \
         CAST(@@optimizer_switch AS CHAR)",
    )
    .fetch_one(&mut *connection)
    .await?;
    let limit = if version.contains("MariaDB") {
        format!("max_statement_time = {}", limits.timeout.as_secs_f64())
    } else {
        format!("max_execution_time = {}", limits.timeout.as_millis())
    };
    // MySQL 8.4 mixes up the parameters when it moves a condition into a derived table with a
    // UNION, and then leaves out rows without an error. MariaDB does not have the switch.
    let switch = if switches.contains("derived_condition_pushdown=") {
        ", optimizer_switch = 'derived_condition_pushdown=off'"
    } else {
        ""
    };
    let setup = format!(
        "SET SESSION sql_mode = '{}', {limit}{switch}; SET SESSION TRANSACTION READ ONLY; \
         START TRANSACTION READ ONLY",
        plain_quotes(&mode)
    );
    connection.execute(sqlx::raw_sql(AssertSqlSafe(setup))).await?;
    Ok(())
}

/// Lets the server work in the report's time zone, so that a day in a filter is the day the
/// report shows. Returns false if it stays at UTC, because it does not know the zone.
async fn use_time_zone(connection: &mut MySqlConnection, zone: Tz) -> bool {
    let names = std::iter::once(zone.name().to_owned()).chain(only_offset(zone));
    for name in names {
        let sql = format!("SET SESSION time_zone = '{name}'");
        if connection.execute(sqlx::raw_sql(AssertSqlSafe(sql))).await.is_ok() {
            return true;
        }
    }
    false
}

/// Such as "+05:30", if the zone has had no other in the years a TIMESTAMP can hold.
fn only_offset(zone: Tz) -> Option<String> {
    let months = (1970..2039).flat_map(|y| (1..=12).map(move |m| (y, m)));
    let mut offsets = months.filter_map(|(y, m)| {
        let start = NaiveDate::from_ymd_opt(y, m, 1)?.and_hms_opt(0, 0, 0)?;
        Some(zone.offset_from_utc_datetime(&start).fix().to_string())
    });
    let first = offsets.next()?;
    offsets.all(|o| o == first).then_some(first)
}

/// Drops the modes that change what a quote means, so that the server and `sql.rs` agree on
/// where a string ends. Some of them are combinations that would switch others on.
fn plain_quotes(mode: &str) -> String {
    let changes = [
        "ANSI",
        "ANSI_QUOTES",
        "NO_BACKSLASH_ESCAPES",
        "DB2",
        "MAXDB",
        "MSSQL",
        "ORACLE",
        "POSTGRESQL",
    ];
    let is_name = |m: &&str| m.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let kept = mode.split(',').filter(|m| !changes.contains(m)).filter(is_name);
    kept.collect::<Vec<_>>().join(",")
}

/// The only place where text written by a user is run as SQL. Preparing it means a second
/// statement after a semicolon is rejected by the server.
async fn run(
    connection: &mut MySqlConnection,
    sql: String,
    arguments: MySqlArguments,
    limits: Limits,
    from_utc: Option<Tz>,
) -> Result<DataTable, DataError> {
    let fail = |e: sqlx::Error| database_error(&e, limits);
    let statement = connection.prepare(AssertSqlSafe(sql).into_sql_str()).await.map_err(fail)?;
    if statement.columns().is_empty() {
        return Err(DataError::Invalid("the query does not return any columns".into()));
    }
    let mut columns = Vec::new();
    let mut text_size = 0;
    let mut rows = Vec::new();
    {
        let mut stream = statement.query_with(arguments).fetch(&mut *connection);
        while let Some(row) = stream.try_next().await.map_err(fail)? {
            if rows.len() == limits.rows {
                return Err(DataError::TooManyRows(limits.rows));
            }
            if columns.is_empty() {
                // More reliable than the statement, which cannot know the type of `SELECT ?`.
                columns = describe_columns(row.columns())?;
            }
            let values = columns.iter().enumerate().map(|(i, c)| {
                read(&row, i, from_utc).map_err(|message| {
                    DataError::Invalid(format!(
                        "row {}, column \"{}\": {message}",
                        rows.len() + 1,
                        c.name
                    ))
                })
            });
            let values = values.collect::<Result<Vec<_>, _>>()?;
            count_text(&mut text_size, &values, limits)?;
            rows.push(values);
        }
    }
    if rows.is_empty() {
        columns = describe_columns(statement.columns())?;
    }
    DataTable::new(columns, rows).map_err(DataError::Invalid)
}

fn describe_columns(columns: &[MySqlColumn]) -> Result<Vec<Column>, DataError> {
    let describe = |column: &MySqlColumn| {
        let data_type = data_type(column.type_info()).ok_or_else(|| {
            DataError::Invalid(format!(
                "column \"{0}\" has the type {1}, which reports cannot use; try HEX(`{0}`) or \
                 CONVERT(`{0}` USING utf8mb4)",
                column.name(),
                column.type_info().name()
            ))
        })?;
        Ok(Column { name: column.name().into(), data_type })
    };
    columns.iter().map(describe).collect()
}

fn data_type(info: &MySqlTypeInfo) -> Option<DataType> {
    Some(match info.name() {
        "BOOLEAN" => DataType::Boolean,
        "TINYINT" | "SMALLINT" | "MEDIUMINT" | "INT" | "BIGINT" | "TINYINT UNSIGNED"
        | "SMALLINT UNSIGNED" | "MEDIUMINT UNSIGNED" | "INT UNSIGNED" | "BIGINT UNSIGNED"
        | "YEAR" | "BIT" => DataType::Integer,
        "FLOAT" | "DOUBLE" | "DECIMAL" => DataType::Decimal,
        "DATE" => DataType::Date,
        "DATETIME" | "TIMESTAMP" => DataType::DateTime,
        "TIME" | "JSON" | "ENUM" | "SET" | "NULL" => DataType::Text,
        // The name says BINARY for text with a case-sensitive collation too.
        _ if <str as Type<MySql>>::compatible(info) => DataType::Text,
        _ => return None,
    })
}

/// `from_utc` is the report's time zone if the server did not switch to it.
fn read(row: &MySqlRow, index: usize, from_utc: Option<Tz>) -> Result<Value, String> {
    // The type is checked by hand, because sqlx is stricter than needed.
    fn get<'r, T: Decode<'r, MySql>>(row: &'r MySqlRow, index: usize) -> Result<T, String> {
        row.try_get_unchecked(index).map_err(|e| match e {
            sqlx::Error::ColumnDecode { source, .. } => source.to_string(),
            other => other.to_string(),
        })
    }
    let raw = row.try_get_raw(index).map_err(|e| e.to_string())?;
    if raw.is_null() {
        return Ok(Value::Null);
    }
    let info = raw.type_info().into_owned();
    Ok(match info.name() {
        // MySQL has no real booleans. TINYINT(1) stands for one, but can hold any small number.
        "BOOLEAN" => match get::<i8>(row, index)? {
            0 => Value::Bool(false),
            1 => Value::Bool(true),
            n => return Err(format!("{n} is not true or false; use CAST(... AS SIGNED)")),
        },
        "TINYINT" | "SMALLINT" | "MEDIUMINT" | "INT" | "BIGINT" => Value::Int(get(row, index)?),
        "TINYINT UNSIGNED" | "SMALLINT UNSIGNED" | "MEDIUMINT UNSIGNED" | "INT UNSIGNED"
        | "BIGINT UNSIGNED" | "YEAR" | "BIT" => {
            let number: u64 = get(row, index)?;
            Value::Int(number.try_into().map_err(|_| {
                format!("{number} is too large for a whole number; use CAST(... AS DECIMAL(20))")
            })?)
        }
        "FLOAT" => float(get::<f32>(row, index)?.to_string())?,
        "DOUBLE" => float(get::<f64>(row, index)?.to_string())?,
        // Sent as text. The decoder in sqlx would round a number with too many digits.
        "DECIMAL" => Value::Decimal(exact(get(row, index)?)?),
        "DATE" => Value::Date(get::<NaiveDate>(row, index)?),
        "DATETIME" => Value::DateTime(get::<NaiveDateTime>(row, index)?),
        "TIMESTAMP" => {
            let at = get::<NaiveDateTime>(row, index)?;
            Value::DateTime(from_utc.map_or(at, |z| z.from_utc_datetime(&at).naive_local()))
        }
        "TIME" => text(get::<MySqlTime>(row, index)?.to_string())?,
        _ => text(get(row, index)?)?,
    })
}

fn add_argument(
    arguments: &mut MySqlArguments,
    data_type: DataType,
    value: &Value,
) -> Result<(), DataError> {
    macro_rules! bind {
        ($variant:ident, $type:ty, $convert:expr) => {
            arguments.add::<Option<$type>>(match value {
                Value::$variant(v) => Some($convert(v)),
                _ => None,
            })
        };
    }
    match data_type {
        DataType::Text => bind!(Text, String, |t: &std::sync::Arc<str>| t.to_string()),
        DataType::Integer => bind!(Int, i64, i64::clone),
        DataType::Decimal => bind!(Decimal, Decimal, Decimal::clone),
        DataType::Boolean => bind!(Bool, bool, bool::clone),
        DataType::Date => bind!(Date, NaiveDate, NaiveDate::clone),
        DataType::DateTime => bind!(DateTime, NaiveDateTime, NaiveDateTime::clone),
    }
    .map_err(|e| DataError::Invalid(e.to_string()))
}

fn database_error(error: &sqlx::Error, limits: Limits) -> DataError {
    let number = error
        .as_database_error()
        .and_then(|e| e.try_downcast_ref::<MySqlDatabaseError>())
        .map(MySqlDatabaseError::number);
    // The time limits of MySQL and MariaDB.
    if matches!(number, Some(3024 | 1969)) {
        return DataError::TimedOut(limits.timeout);
    }
    DataError::Database(describe(error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets() {
        assert_eq!(only_offset(chrono_tz::Asia::Kolkata).as_deref(), Some("+05:30"));
        assert_eq!(only_offset(chrono_tz::UTC).as_deref(), Some("+00:00"));
        assert_eq!(only_offset(chrono_tz::Europe::Berlin), None);
        // Changed for good in 1982.
        assert_eq!(only_offset(chrono_tz::Asia::Singapore), None);
    }

    #[test]
    fn modes() {
        assert_eq!(
            plain_quotes("PIPES_AS_CONCAT,ANSI_QUOTES,ANSI,ONLY_FULL_GROUP_BY"),
            "PIPES_AS_CONCAT,ONLY_FULL_GROUP_BY"
        );
        assert_eq!(plain_quotes("NO_BACKSLASH_ESCAPES"), "");
        assert_eq!(plain_quotes(""), "");
    }
}
