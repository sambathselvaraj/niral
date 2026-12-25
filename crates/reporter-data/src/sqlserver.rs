//! Microsoft SQL Server.

use crate::read::{BAD_CERTIFICATE, exact, float, text};
use crate::sql::bind_each;
use crate::{CONNECT_TIMEOUT, DataError, Dialect, Limits, Params, Server, Tls, count_text};
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use chrono_tz::Tz;
use futures_util::TryStreamExt;
use reporter_engine::model::DataType;
use reporter_engine::value::{Column, DataTable, Value};
use rust_decimal::Decimal;
use std::time::Duration;
use tiberius::{
    AuthMethod, Client, ColumnData, ColumnType, Config, EncryptionLevel, Query, QueryItem, Row,
};
use tokio::net::TcpStream;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

type Connection = Client<Compat<TcpStream>>;

/// Above this, a `money` value read as a float is no longer exact to four decimals.
const EXACT_MONEY: f64 = 900_000_000_000.0;

async fn connect(server: &Server, password: &str) -> Result<Connection, DataError> {
    let mut config = Config::new();
    config.host(&server.host);
    config.port(server.port);
    config.database(&server.database);
    config.application_name("reporter");
    config.authentication(AuthMethod::sql_server(&server.user, password));
    // The time limits are kept here instead, for the query as a whole.
    config.command_timeout(None);
    config.encryption(match server.tls {
        Tls::Prefer => EncryptionLevel::On,
        Tls::Require | Tls::Verify => EncryptionLevel::Required,
        Tls::Disable => EncryptionLevel::NotSupported,
    });
    if server.tls == Tls::Verify {
        config.trust_webpki_roots();
    } else {
        config.trust_cert();
    }
    let work = async {
        let stream = TcpStream::connect((server.host.as_str(), server.port))
            .await
            .map_err(|e| e.kind().to_string())?;
        stream.set_nodelay(true).map_err(|e| e.kind().to_string())?;
        Client::connect(config, stream.compat_write()).await.map_err(|e| describe(&e))
    };
    match tokio::time::timeout(CONNECT_TIMEOUT, work).await {
        Ok(result) => result.map_err(DataError::Connection),
        Err(_) => Err(DataError::Connection("the server did not answer".into())),
    }
}

/// Checks that a connection works.
pub async fn test(server: &Server, password: &str) -> Result<(), DataError> {
    let connection = connect(server, password).await?;
    // Signing in was the check; a failure to say goodbye does not matter.
    let _ = connection.close().await;
    Ok(())
}

/// Runs a query. SQL Server has no read-only transactions, so what the query changes is
/// undone at the end. A query can get around that: only the rights of the login are a real
/// boundary.
pub async fn query(
    server: &Server,
    password: &str,
    sql: &str,
    params: &Params,
    limits: Limits,
    time_zone: Tz,
) -> Result<DataTable, DataError> {
    let bound = bind_each(sql, params, Dialect::Sqlserver)?;
    let mut query = Query::new(bound.sql);
    for (data_type, value) in bound.values {
        add_argument(&mut query, data_type, value);
    }
    let mut connection = connect(server, password).await?;
    let work = async {
        connection.begin_transaction().await.map_err(|e| DataError::Database(describe(&e)))?;
        run(&mut connection, query, limits, time_zone).await
    };
    let Ok(result) = tokio::time::timeout(limits.timeout, work).await else {
        // Otherwise the server might keep working on it.
        let _ = tokio::time::timeout(Duration::from_secs(2), connection.cancel_query()).await;
        return Err(DataError::TimedOut(limits.timeout));
    };
    // Closing the connection undoes the transaction, also after an error.
    if result.is_ok() {
        let _ = connection.close().await;
    }
    result
}

/// The only place where text written by a user is run as SQL.
async fn run(
    connection: &mut Connection,
    query: Query<'_>,
    limits: Limits,
    time_zone: Tz,
) -> Result<DataTable, DataError> {
    let fail = |e: tiberius::error::Error| DataError::Database(describe(&e));
    let mut columns: Vec<Column> = Vec::new();
    let mut text_size = 0;
    let mut rows = Vec::new();
    // Read to the end, because an error can follow the rows.
    let mut stream = query.query(connection).await.map_err(fail)?;
    while let Some(item) = stream.try_next().await.map_err(fail)? {
        let row = match item {
            QueryItem::Metadata(_) if !columns.is_empty() => {
                return Err(DataError::Invalid(
                    "the query returns more than one result; keep a single SELECT".into(),
                ));
            }
            QueryItem::Metadata(metadata) => {
                columns =
                    metadata.columns().iter().map(describe_column).collect::<Result<_, _>>()?;
                continue;
            }
            QueryItem::Row(row) => row,
        };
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
    if columns.is_empty() {
        return Err(DataError::Invalid("the query does not return any columns".into()));
    }
    DataTable::new(columns, rows).map_err(DataError::Invalid)
}

fn describe_column(column: &tiberius::Column) -> Result<Column, DataError> {
    let name = column.name();
    let data_type = match column.column_type() {
        ColumnType::Bit | ColumnType::Bitn => DataType::Boolean,
        ColumnType::Int1
        | ColumnType::Int2
        | ColumnType::Int4
        | ColumnType::Int8
        | ColumnType::Intn => DataType::Integer,
        ColumnType::Float4
        | ColumnType::Float8
        | ColumnType::Floatn
        | ColumnType::Money
        | ColumnType::Money4
        | ColumnType::Decimaln
        | ColumnType::Numericn => DataType::Decimal,
        ColumnType::Daten => DataType::Date,
        ColumnType::Datetime
        | ColumnType::Datetime4
        | ColumnType::Datetimen
        | ColumnType::Datetime2
        | ColumnType::DatetimeOffsetn => DataType::DateTime,
        ColumnType::BigVarChar
        | ColumnType::BigChar
        | ColumnType::NVarchar
        | ColumnType::NChar
        | ColumnType::Text
        | ColumnType::NText
        | ColumnType::Guid
        | ColumnType::Timen
        | ColumnType::Xml
        | ColumnType::Null => DataType::Text,
        ColumnType::BigVarBin
        | ColumnType::BigBinary
        | ColumnType::Image
        | ColumnType::Udt
        | ColumnType::SSVariant => {
            return Err(DataError::Invalid(format!(
                "column \"{name}\" has a type that reports cannot use; try \
                 CONVERT(nvarchar(max), [{name}])"
            )));
        }
    };
    Ok(Column { name: name.into(), data_type })
}

fn read(row: &Row, index: usize, time_zone: Tz) -> Result<Value, String> {
    let data = row.get_column_data(index).map_err(|e| e.to_string())?;
    let is_money =
        matches!(row.columns()[index].column_type(), ColumnType::Money | ColumnType::Money4);
    macro_rules! get {
        ($type:ty) => {
            match row.try_get::<$type, _>(index).map_err(|e| e.to_string())? {
                Some(value) => value,
                None => return Ok(Value::Null),
            }
        };
    }
    Ok(match data {
        ColumnData::Bit(Some(b)) => Value::Bool(*b),
        ColumnData::U8(Some(n)) => Value::Int((*n).into()),
        ColumnData::I16(Some(n)) => Value::Int((*n).into()),
        ColumnData::I32(Some(n)) => Value::Int((*n).into()),
        ColumnData::I64(Some(n)) => Value::Int(*n),
        ColumnData::F64(Some(f)) if is_money => {
            if f.abs() > EXACT_MONEY {
                return Err("the amount is too large; use CAST(... AS decimal(19, 4))".into());
            }
            Value::Decimal(exact(&format!("{f:.4}"))?)
        }
        ColumnData::F32(Some(f)) => float(f.to_string())?,
        ColumnData::F64(Some(f)) => float(f.to_string())?,
        ColumnData::Numeric(Some(n)) => Value::Decimal(numeric(n.value(), n.scale())?),
        ColumnData::String(Some(t)) => text(t.to_string())?,
        ColumnData::Xml(Some(x)) => text(x.to_string())?,
        // As SQL Server itself writes them.
        ColumnData::Guid(Some(g)) => text(g.to_string().to_uppercase())?,
        ColumnData::Date(_) => Value::Date(get!(NaiveDate)),
        ColumnData::Time(_) => text(get!(NaiveTime).to_string())?,
        ColumnData::DateTime(_) | ColumnData::SmallDateTime(_) | ColumnData::DateTime2(_) => {
            Value::DateTime(get!(NaiveDateTime))
        }
        ColumnData::DateTimeOffset(_) => {
            Value::DateTime(get!(DateTime<Utc>).with_timezone(&time_zone).naive_local())
        }
        ColumnData::Binary(Some(_)) => return Err("binary data cannot be used".into()),
        _ => Value::Null,
    })
}

/// The driver's own conversion panics on a number that does not fit.
fn numeric(mut value: i128, scale: u8) -> Result<Decimal, String> {
    let mut scale = u32::from(scale);
    loop {
        match Decimal::try_from_i128_with_scale(value, scale) {
            Ok(number) => return Ok(number),
            // Trailing zeros carry no value, so they must not make a number too long.
            Err(_) if scale > 0 && value % 10 == 0 => {
                value /= 10;
                scale -= 1;
            }
            Err(_) => {
                return Err("the number has more than 28 digits; round it in the query".into());
            }
        }
    }
}

fn add_argument(query: &mut Query<'_>, data_type: DataType, value: &Value) {
    macro_rules! bind {
        ($variant:ident, $type:ty, $convert:expr) => {{
            let value: Option<$type> = match value {
                Value::$variant(v) => Some($convert(v)),
                _ => None,
            };
            query.bind(value)
        }};
    }
    match data_type {
        DataType::Text => bind!(Text, String, |t: &std::sync::Arc<str>| t.to_string()),
        DataType::Integer => bind!(Int, i64, i64::clone),
        DataType::Decimal => bind!(Decimal, Decimal, Decimal::clone),
        DataType::Boolean => bind!(Bool, bool, bool::clone),
        DataType::Date => bind!(Date, NaiveDate, NaiveDate::clone),
        DataType::DateTime => bind!(DateTime, NaiveDateTime, NaiveDateTime::clone),
    }
}

/// The server's message only. Other errors can include connection details.
fn describe(error: &tiberius::error::Error) -> String {
    use tiberius::error::Error;
    match error {
        Error::Server(e) => e.message().to_owned(),
        Error::Io { kind, .. } => kind.to_string(),
        Error::Tls(e) if e.contains("certificate was rejected") => BAD_CERTIFICATE.into(),
        Error::Tls(_) => "a secure connection could not be set up".into(),
        Error::Routing { .. } => {
            "the server sends connections elsewhere; for Azure, set its connection policy to Proxy"
                .into()
        }
        _ => "the connection failed".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numerics() {
        for (value, scale, expected) in [
            (0, 0, "0"),
            (-1234, 2, "-12.34"),
            (5, 28, "0.0000000000000000000000000005"),
            (10_i128.pow(37), 37, "1.0000000000000000000000000000"),
        ] {
            assert_eq!(numeric(value, scale).unwrap().to_string(), expected);
        }
        assert!(numeric(10_i128.pow(37) + 1, 37).is_err());
        assert!(numeric(i128::MAX, 0).is_err());
    }
}
