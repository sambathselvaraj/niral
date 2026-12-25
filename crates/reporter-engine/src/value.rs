use crate::model::DataType;
use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use rust_decimal::Decimal;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

/// One cell of data. Date-times are wall-clock times in the report's time zone: sources
/// convert absolute instants when loading.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Decimal(Decimal),
    Date(NaiveDate),
    DateTime(NaiveDateTime),
    Text(Arc<str>),
}

impl Value {
    pub fn from_json(json: &serde_json::Value) -> Result<Value, String> {
        use serde_json::Value as Json;
        Ok(match json {
            Json::Null => Value::Null,
            Json::Bool(b) => Value::Bool(*b),
            Json::Number(n) => match n.as_i64() {
                Some(i) => Value::Int(i),
                None => Value::Decimal(
                    parse_decimal(&n.to_string()).ok_or_else(|| format!("{n} is out of range"))?,
                ),
            },
            Json::String(s) => Value::Text(s.as_str().into()),
            Json::Array(_) | Json::Object(_) => return Err("lists cannot be cell values".into()),
        })
    }

    /// Decimals become text, because many JSON readers would round them.
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Value::Null => serde_json::Value::Null,
            Value::Bool(b) => (*b).into(),
            Value::Int(i) => (*i).into(),
            other => other.to_plain_text().into(),
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    pub fn as_decimal(&self) -> Option<Decimal> {
        match self {
            Value::Int(i) => Some(Decimal::from(*i)),
            Value::Decimal(d) => Some(*d),
            _ => None,
        }
    }

    fn as_datetime(&self) -> Option<NaiveDateTime> {
        match self {
            Value::Date(d) => Some(d.and_time(NaiveTime::MIN)),
            Value::DateTime(t) => Some(*t),
            _ => None,
        }
    }

    pub fn data_type(&self) -> Option<DataType> {
        Some(match self {
            Value::Null => return None,
            Value::Bool(_) => DataType::Boolean,
            Value::Int(_) => DataType::Integer,
            Value::Decimal(_) => DataType::Decimal,
            Value::Date(_) => DataType::Date,
            Value::DateTime(_) => DataType::DateTime,
            Value::Text(_) => DataType::Text,
        })
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Int(_) => "integer",
            Value::Decimal(_) => "decimal",
            Value::Date(_) => "date",
            Value::DateTime(_) => "date_time",
            Value::Text(_) => "text",
        }
    }

    fn rank(&self) -> u8 {
        match self {
            Value::Null => 0,
            Value::Bool(_) => 1,
            Value::Int(_) | Value::Decimal(_) => 2,
            Value::Date(_) | Value::DateTime(_) => 3,
            Value::Text(_) => 4,
        }
    }

    /// Total order for sorting: nulls first, then by kind, then by value.
    pub fn sort_cmp(&self, other: &Value) -> Ordering {
        if let (Some(a), Some(b)) = (self.as_decimal(), other.as_decimal()) {
            return a.cmp(&b);
        }
        if let (Some(a), Some(b)) = (self.as_datetime(), other.as_datetime()) {
            return a.cmp(&b);
        }
        match (self, other) {
            (Value::Bool(a), Value::Bool(b)) => a.cmp(b),
            (Value::Text(a), Value::Text(b)) => a.cmp(b),
            _ => self.rank().cmp(&other.rank()),
        }
    }

    /// Makes `1` and `1.0` the same grouping key.
    pub fn group_key(self) -> Value {
        match self {
            Value::Int(i) => Value::Decimal(Decimal::from(i)),
            Value::Decimal(d) => Value::Decimal(d.normalize()),
            other => other,
        }
    }

    /// Converts to a declared column type. `None` means the value does not fit it.
    pub fn convert(&self, to: DataType) -> Option<Value> {
        let text = match self {
            Value::Text(t) => Some(t.trim()),
            _ => None,
        };
        Some(match (to, self) {
            (_, Value::Null) => Value::Null,
            (DataType::Text, Value::Text(_)) => self.clone(),
            (DataType::Text, _) => Value::Text(self.to_plain_text().into()),
            _ if text == Some("") => Value::Null,
            (DataType::Integer, Value::Int(_)) => self.clone(),
            (DataType::Integer, Value::Decimal(d)) if d.is_integer() => {
                Value::Int(i64::try_from(*d).ok()?)
            }
            (DataType::Integer, Value::Text(_)) => Value::Int(text?.parse().ok()?),
            (DataType::Decimal, Value::Int(i)) => Value::Decimal(Decimal::from(*i)),
            (DataType::Decimal, Value::Decimal(_)) => self.clone(),
            (DataType::Decimal, Value::Text(_)) => Value::Decimal(parse_decimal(text?)?),
            (DataType::Boolean, Value::Bool(_)) => self.clone(),
            (DataType::Boolean, Value::Int(i @ (0 | 1))) => Value::Bool(*i == 1),
            (DataType::Boolean, Value::Text(_)) => match text?.to_ascii_lowercase().as_str() {
                "true" | "yes" | "1" => Value::Bool(true),
                "false" | "no" | "0" => Value::Bool(false),
                _ => return None,
            },
            (DataType::Date, Value::Date(_)) => self.clone(),
            (DataType::Date, Value::DateTime(t)) => Value::Date(t.date()),
            (DataType::Date, Value::Text(_)) => Value::Date(parse_datetime(text?)?.date()),
            (DataType::DateTime, Value::DateTime(_)) => self.clone(),
            (DataType::DateTime, Value::Date(_)) => Value::DateTime(self.as_datetime()?),
            (DataType::DateTime, Value::Text(_)) => Value::DateTime(parse_datetime(text?)?),
            _ => return None,
        })
    }

    /// Locale-independent text, as used by string concatenation.
    pub fn to_plain_text(&self) -> String {
        match self {
            Value::Null => String::new(),
            Value::Bool(b) => b.to_string(),
            Value::Int(i) => i.to_string(),
            Value::Decimal(d) => d.to_string(),
            Value::Date(d) => d.format("%Y-%m-%d").to_string(),
            Value::DateTime(t) => t.format("%Y-%m-%d %H:%M:%S").to_string(),
            Value::Text(t) => t.to_string(),
        }
    }
}

/// Exact parse: more digits than `Decimal` can hold is an error, never a rounding.
pub fn parse_decimal(text: &str) -> Option<Decimal> {
    Decimal::from_str_exact(text).or_else(|_| Decimal::from_scientific(text)).ok()
}

pub fn parse_datetime(text: &str) -> Option<NaiveDateTime> {
    const FORMATS: [&str; 4] =
        ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M"];
    FORMATS.iter().find_map(|f| NaiveDateTime::parse_from_str(text, f).ok()).or_else(|| {
        let date = NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()?;
        Some(date.and_time(NaiveTime::MIN))
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub name: String,
    pub data_type: DataType,
}

/// A loaded dataset.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DataTable {
    columns: Vec<Column>,
    index: HashMap<String, usize>,
    rows: Vec<Vec<Value>>,
}

impl DataTable {
    /// Every row must have one value per column.
    pub fn new(columns: Vec<Column>, rows: Vec<Vec<Value>>) -> Result<Self, String> {
        let mut index = HashMap::with_capacity(columns.len());
        for (i, column) in columns.iter().enumerate() {
            if index.insert(column.name.clone(), i).is_some() {
                return Err(format!("column \"{}\" appears more than once", column.name));
            }
        }
        if let Some(i) = rows.iter().position(|r| r.len() != columns.len()) {
            return Err(format!(
                "row {} has {} values for {} columns",
                i + 1,
                rows[i].len(),
                columns.len()
            ));
        }
        Ok(DataTable { columns, index, rows })
    }

    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    pub fn rows(&self) -> &[Vec<Value>] {
        &self.rows
    }

    pub fn get(&self, row: usize, column: &str) -> Option<&Value> {
        let column = *self.index.get(column)?;
        self.rows.get(row)?.get(column)
    }

    /// Reads `{"columns": [{"name", "type"}], "rows": [[...]]}`. Write long decimals as
    /// strings: a JSON number carries only about 15 exact digits.
    pub fn from_json(json: &serde_json::Value) -> Result<Self, String> {
        #[derive(serde::Deserialize)]
        struct Raw {
            columns: Vec<crate::model::ColumnType>,
            rows: Vec<Vec<serde_json::Value>>,
        }
        let raw = <Raw as serde::Deserialize>::deserialize(json).map_err(|e| e.to_string())?;
        let rows = raw
            .rows
            .iter()
            .map(|r| r.iter().map(Value::from_json).collect::<Result<_, _>>())
            .collect::<Result<_, _>>()?;
        Self::typed(&raw.columns, rows)
    }

    /// Builds a table, converting every value to its column's type.
    pub fn typed(
        columns: &[crate::model::ColumnType],
        rows: Vec<Vec<Value>>,
    ) -> Result<Self, String> {
        let named = columns
            .iter()
            .map(|c| Column { name: c.name.clone(), data_type: c.data_type })
            .collect();
        DataTable::new(named, rows)?.with_types(columns)
    }

    /// Builds a table from values whose column types are not declared, or only hinted at.
    /// A hint applies if every value fits it. Mixed columns become text.
    pub fn inferred(
        columns: Vec<(String, Option<DataType>)>,
        mut rows: Vec<Vec<Value>>,
    ) -> Result<Self, String> {
        let mut named = Vec::with_capacity(columns.len());
        for (i, (name, hint)) in columns.into_iter().enumerate() {
            let values = || rows.iter().filter_map(|r| r.get(i)).filter(|v| !v.is_null());
            let hinted = hint.filter(|h| values().all(|v| v.convert(*h).is_some()));
            let data_type = hinted.unwrap_or_else(|| {
                let mut types = values().map(Value::data_type);
                let first = types.next().flatten().unwrap_or(DataType::Text);
                types.flatten().fold(first, |a, b| match (a, b) {
                    (a, b) if a == b => a,
                    (DataType::Integer, DataType::Decimal)
                    | (DataType::Decimal, DataType::Integer) => DataType::Decimal,
                    (DataType::Date, DataType::DateTime) | (DataType::DateTime, DataType::Date) => {
                        DataType::DateTime
                    }
                    _ => DataType::Text,
                })
            });
            for row in &mut rows {
                if let Some(value) = row.get_mut(i)
                    && let Some(converted) = value.convert(data_type)
                {
                    *value = converted;
                }
            }
            named.push(Column { name, data_type });
        }
        DataTable::new(named, rows)
    }

    /// Replaces column types, converting the values.
    pub fn with_types(mut self, types: &[crate::model::ColumnType]) -> Result<Self, String> {
        for t in types {
            let i = *self
                .index
                .get(&t.name)
                .ok_or_else(|| format!("there is no column \"{}\"", t.name))?;
            self.columns[i].data_type = t.data_type;
            for (n, row) in self.rows.iter_mut().enumerate() {
                row[i] = row[i].convert(t.data_type).ok_or_else(|| {
                    format!(
                        "row {}, column \"{}\": \"{}\" is not a valid {:?}",
                        n + 1,
                        t.name,
                        row[i].to_plain_text(),
                        t.data_type
                    )
                })?;
            }
        }
        Ok(self)
    }
}
