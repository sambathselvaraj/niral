use crate::sql::{Dialect, bind};
use crate::{DataError, Limits, MAX_TEXT, Param, Params, count_text};
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use chrono_tz::Tz;
use futures_util::TryStreamExt;
use reporter_engine::ParamValue;
use reporter_engine::model::DataType;
use reporter_engine::value::{Column, DataTable, Value, parse_decimal};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::postgres::{
    PgArguments, PgConnectOptions, PgConnection, PgHasArrayType, PgRow, PgSslMode, PgTypeInfo,
    PgTypeKind, PgValueFormat,
};
use sqlx::{
    Arguments, AssertSqlSafe, Column as _, ConnectOptions, Connection, Decode, Executor, Row,
    SqlSafeStr, Statement, Type, TypeInfo, ValueRef,
};
use std::sync::Arc;
use std::time::Duration;

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[cfg_attr(feature = "types", ts(rename = "PostgresSettings"))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    pub database: String,
    pub user: String,
    #[serde(default)]
    pub tls: Tls,
}

fn default_port() -> u16 {
    5432
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tls {
    /// Encrypts when the server supports it.
    #[default]
    Prefer,
    /// Encrypts, without checking who the server is.
    Require,
    /// Encrypts and checks the server's certificate and name.
    Verify,
    Disable,
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Each query gets its own connection, so nothing a query does to its session can affect
/// anyone else's.
async fn connect(settings: &Settings, password: &str) -> Result<PgConnection, DataError> {
    let options = PgConnectOptions::new_without_pgpass()
        .host(&settings.host)
        .port(settings.port)
        .database(&settings.database)
        .username(&settings.user)
        .password(password)
        .application_name("reporter")
        .ssl_mode(match settings.tls {
            Tls::Prefer => PgSslMode::Prefer,
            Tls::Require => PgSslMode::Require,
            Tls::Verify => PgSslMode::VerifyFull,
            Tls::Disable => PgSslMode::Disable,
        })
        .disable_statement_logging();
    match tokio::time::timeout(CONNECT_TIMEOUT, options.connect()).await {
        Ok(Ok(connection)) => Ok(connection),
        Ok(Err(e)) => Err(DataError::Connection(describe(&e))),
        Err(_) => Err(DataError::Connection("the server did not answer".into())),
    }
}

/// Checks that a connection works.
pub async fn test(settings: &Settings, password: &str) -> Result<(), DataError> {
    let mut connection = connect(settings, password).await?;
    connection.ping().await.map_err(|e| DataError::Connection(describe(&e)))?;
    // The check is done; a failure to say goodbye does not matter.
    let _ = connection.close().await;
    Ok(())
}

/// Runs one read-only statement. Dropping the future abandons it, and the server ends it
/// at the timeout at the latest.
pub async fn query(
    settings: &Settings,
    password: &str,
    sql: &str,
    params: &Params,
    limits: Limits,
    time_zone: Tz,
) -> Result<DataTable, DataError> {
    let bound = bind(sql, params, Dialect::Postgres)?;
    let mut arguments = PgArguments::default();
    let mut types = Vec::with_capacity(bound.values.len());
    for value in bound.values {
        types.push(argument_type(value));
        add_argument(&mut arguments, value)?;
    }
    let work = async {
        let mut connection = connect(settings, password).await?;
        // The database role is the real boundary. This stops accidents.
        let setup = format!(
            "BEGIN READ ONLY; SET LOCAL statement_timeout = {}; SET LOCAL TimeZone = 'UTC'",
            limits.timeout.as_millis()
        );
        connection
            .execute(sqlx::raw_sql(AssertSqlSafe(setup)))
            .await
            .map_err(|e| database_error(&e, limits))?;
        let table = run(&mut connection, bound.sql, &types, arguments, limits, time_zone).await?;
        // The transaction never wrote anything, so losing it is harmless.
        let _ = connection.close().await;
        Ok(table)
    };
    tokio::time::timeout(limits.timeout + CONNECT_TIMEOUT, work)
        .await
        .map_err(|_| DataError::TimedOut(limits.timeout))?
}

/// The only place where text written by a user is run as SQL. Preparing it means a second
/// statement after a semicolon is rejected by the server.
async fn run(
    connection: &mut PgConnection,
    sql: String,
    types: &[PgTypeInfo],
    arguments: PgArguments,
    limits: Limits,
    time_zone: Tz,
) -> Result<DataTable, DataError> {
    let fail = |e: sqlx::Error| database_error(&e, limits);
    let statement =
        connection.prepare_with(AssertSqlSafe(sql).into_sql_str(), types).await.map_err(fail)?;
    let mut columns = Vec::new();
    for column in statement.columns() {
        let data_type = data_type(column.type_info()).ok_or_else(|| {
            DataError::Invalid(format!(
                "column \"{0}\" has the type {1}, which reports cannot use; try \"{0}\"::text",
                column.name(),
                column.type_info().name()
            ))
        })?;
        columns.push(Column { name: column.name().into(), data_type });
    }
    if columns.is_empty() {
        return Err(DataError::Invalid("the query does not return any columns".into()));
    }
    let mut text_size = 0;
    let mut rows = Vec::new();
    {
        let mut stream = statement.query_with(arguments).fetch(&mut *connection);
        while let Some(row) = stream.try_next().await.map_err(fail)? {
            if rows.len() == limits.rows {
                return Err(DataError::TooManyRows(limits.rows));
            }
            let values = columns.iter().enumerate().map(|(i, c)| {
                read(&row, i, time_zone).map_err(|message| {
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
    DataTable::new(columns, rows).map_err(DataError::Invalid)
}

fn data_type(info: &PgTypeInfo) -> Option<DataType> {
    match info.kind() {
        PgTypeKind::Enum(_) => return Some(DataType::Text),
        PgTypeKind::Domain(inner) => return data_type(inner),
        PgTypeKind::Simple => {}
        _ => return None,
    }
    Some(match info.name() {
        "BOOL" => DataType::Boolean,
        "INT2" | "INT4" | "INT8" => DataType::Integer,
        "FLOAT4" | "FLOAT8" | "NUMERIC" => DataType::Decimal,
        "DATE" => DataType::Date,
        "TIMESTAMP" | "TIMESTAMPTZ" => DataType::DateTime,
        "TEXT" | "VARCHAR" | "CHAR" | "\"CHAR\"" | "NAME" | "UUID" | "JSON" | "JSONB" | "TIME"
        | "citext" => DataType::Text,
        _ => return None,
    })
}

fn base(info: &PgTypeInfo) -> &PgTypeInfo {
    match info.kind() {
        PgTypeKind::Domain(inner) => base(inner),
        _ => info,
    }
}

fn read(row: &PgRow, index: usize, time_zone: Tz) -> Result<Value, String> {
    // The type is checked by hand, because sqlx would refuse domains and enums.
    fn get<'r, T>(row: &'r PgRow, index: usize) -> Result<T, String>
    where
        T: Decode<'r, sqlx::Postgres> + Type<sqlx::Postgres>,
    {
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
    let info = base(&info);
    Ok(match info.name() {
        "BOOL" => Value::Bool(get(row, index)?),
        "INT2" => Value::Int(get::<i16>(row, index)?.into()),
        "INT4" => Value::Int(get::<i32>(row, index)?.into()),
        "INT8" => Value::Int(get(row, index)?),
        "FLOAT4" => float(get::<f32>(row, index)?.to_string())?,
        "FLOAT8" => float(get::<f64>(row, index)?.to_string())?,
        "NUMERIC" => {
            if raw.format() != PgValueFormat::Binary {
                return Err("the number arrived in an unexpected form".into());
            }
            Value::Decimal(numeric(raw.as_bytes().map_err(|e| e.to_string())?)?)
        }
        "DATE" => Value::Date(get::<NaiveDate>(row, index)?),
        "TIMESTAMP" => Value::DateTime(get::<NaiveDateTime>(row, index)?),
        "TIMESTAMPTZ" => Value::DateTime(
            get::<DateTime<Utc>>(row, index)?.with_timezone(&time_zone).naive_local(),
        ),
        "TIME" => text(get::<NaiveTime>(row, index)?.to_string())?,
        "UUID" => text(get::<sqlx::types::Uuid>(row, index)?.to_string())?,
        "JSON" | "JSONB" => text(get::<serde_json::Value>(row, index)?.to_string())?,
        _ => text(get(row, index)?)?,
    })
}

fn text(text: String) -> Result<Value, String> {
    if text.len() > MAX_TEXT {
        Err("the text is too long".into())
    } else {
        Ok(Value::Text(text.into()))
    }
}

/// `text` is the shortest form that identifies the float, so 0.1 stays 0.1.
fn float(text: String) -> Result<Value, String> {
    let value = text.parse::<f64>().ok().filter(|f| f.is_finite()).and(parse_decimal(&text));
    value.map(Value::Decimal).ok_or_else(|| format!("{text} cannot be used in a report"))
}

/// Decodes PostgreSQL's binary NUMERIC exactly. The decoder in sqlx adds the digits up with
/// arithmetic that rounds once a number passes 28 digits.
fn numeric(bytes: &[u8]) -> Result<Decimal, String> {
    let word = |i: usize| {
        let pair = bytes.get(i * 2..i * 2 + 2).ok_or("the number is cut short")?;
        Ok::<_, String>(u16::from_be_bytes([pair[0], pair[1]]))
    };
    let (count, weight, sign, scale) = (word(0)?, word(1)? as i16, word(2)?, word(3)?);
    if !matches!(sign, 0 | 0x4000) {
        return Err("NaN and infinity cannot be used in a report".into());
    }
    let mut digits = String::new();
    if weight < 0 {
        digits.push('0');
    }
    let lowest = -i32::from(scale.div_ceil(4));
    // Digit groups of four, from the highest power of 10,000 down to the last decimal.
    for power in (lowest..=i32::from(weight).max(0)).rev() {
        if power == -1 {
            digits.push('.');
        }
        let index = i32::from(weight) - power;
        let in_range = (0..i32::from(count)).contains(&index);
        let group = if in_range { word(4 + index as usize)? } else { 0 };
        if !(weight < 0 && power == 0) {
            digits.push_str(&format!("{group:04}"));
        }
    }
    if let Some(point) = digits.find('.') {
        digits.truncate(point + 1 + usize::from(scale));
    }
    let digits = digits.trim_start_matches('0');
    let digits = match digits {
        "" => "0".to_owned(),
        d if d.starts_with('.') => format!("0{d}"),
        d => d.to_owned(),
    };
    let value = Decimal::from_str_exact(&digits)
        .or_else(|_| {
            // Trailing zeros carry no value, so they must not make a number too long.
            let short = digits.trim_end_matches('0');
            if digits.contains('.') {
                Decimal::from_str_exact(short)
            } else {
                Err(rust_decimal::Error::ExceedsMaximumPossibleValue)
            }
        })
        .map_err(|_| "the number has more than 28 digits; round it in the query".to_owned())?;
    Ok(if sign == 0x4000 { -value } else { value })
}

/// The server must be told these. Left to guess, it would expect a 4-byte integer for a
/// comparison with an `int` column and reject the 8 bytes sent.
fn argument_type(param: &Param) -> PgTypeInfo {
    fn pick<T: Type<sqlx::Postgres> + PgHasArrayType>(value: &ParamValue) -> PgTypeInfo {
        match value {
            ParamValue::One(_) => T::type_info(),
            ParamValue::Many(_) => T::array_type_info(),
        }
    }
    match param.data_type {
        DataType::Text => pick::<String>(&param.value),
        DataType::Integer => pick::<i64>(&param.value),
        DataType::Decimal => pick::<Decimal>(&param.value),
        DataType::Boolean => pick::<bool>(&param.value),
        DataType::Date => pick::<NaiveDate>(&param.value),
        DataType::DateTime => pick::<NaiveDateTime>(&param.value),
    }
}

fn add_argument(arguments: &mut PgArguments, param: &Param) -> Result<(), DataError> {
    macro_rules! bind {
        ($variant:ident, $type:ty, $convert:expr) => {{
            let one = |v: &Value| match v {
                Value::$variant(v) => Some($convert(v)),
                _ => None,
            };
            match &param.value {
                ParamValue::One(value) => arguments.add::<Option<$type>>(one(value)),
                ParamValue::Many(values) => {
                    arguments.add::<Vec<$type>>(values.iter().filter_map(one).collect())
                }
            }
        }};
    }
    match param.data_type {
        DataType::Text => bind!(Text, String, |t: &Arc<str>| t.to_string()),
        DataType::Integer => bind!(Int, i64, i64::clone),
        DataType::Decimal => bind!(Decimal, Decimal, Decimal::clone),
        DataType::Boolean => bind!(Bool, bool, bool::clone),
        DataType::Date => bind!(Date, NaiveDate, NaiveDate::clone),
        DataType::DateTime => bind!(DateTime, NaiveDateTime, NaiveDateTime::clone),
    }
    .map_err(|e| DataError::Invalid(e.to_string()))
}

fn database_error(error: &sqlx::Error, limits: Limits) -> DataError {
    let code = error.as_database_error().and_then(|e| e.code());
    if code.as_deref() == Some("57014") {
        return DataError::TimedOut(limits.timeout);
    }
    DataError::Database(describe(error))
}

/// The server's message only. Other errors can include connection details.
fn describe(error: &sqlx::Error) -> String {
    match error {
        sqlx::Error::Database(e) => e.message().to_owned(),
        sqlx::Error::Io(e) => e.kind().to_string(),
        sqlx::Error::Tls(_) => "a secure connection could not be set up".into(),
        _ => "the connection failed".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(words: &[i32]) -> Vec<u8> {
        words.iter().flat_map(|w| (*w as u16).to_be_bytes()).collect()
    }

    #[test]
    fn numerics() {
        for (words, expected) in [
            (&[0, 0, 0, 0][..], "0"),
            (&[0, 0, 0, 2], "0.00"),
            (&[2, 0, 0, 2, 12, 3400], "12.34"),
            (&[2, 0, 0x4000, 2, 12, 3400], "-12.34"),
            (&[1, -1, 0, 4, 5], "0.0005"),
            (&[1, -2, 0, 8, 5], "0.00000005"),
            (&[1, 1, 0, 0, 123], "1230000"),
            (&[2, 1, 0, 1, 1, 5], "10005.0"),
        ] {
            assert_eq!(numeric(&encoded(words)).map(|d| d.to_string()).as_deref(), Ok(expected));
        }
        assert!(numeric(&encoded(&[0, 0, 0xC000, 0])).is_err());
        assert!(
            numeric(&encoded(&[8, 7, 0, 0, 9999, 9999, 9999, 9999, 9999, 9999, 9999, 9999]))
                .is_err()
        );
    }
}
