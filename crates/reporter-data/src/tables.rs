//! Writes the SQL for a query that was put together from lists.
//!
//! Its author may not be trusted to write SQL. So names are always quoted, values are always
//! parameters with names made up here, and everything else comes from fixed choices.

use crate::{DataError, Dialect, Param, Params};
use chrono::{Days, NaiveDateTime, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use reporter_engine::ParamValue;
use reporter_engine::model::{ColumnRef, DataType, Filter, Operand, TableQuery, Test};
use reporter_engine::value::Value;

/// PostgreSQL cuts longer names off without an error.
const MAX_NAME: usize = 63;

/// The SQL, and the parameters it uses instead of those of the report.
pub fn build(
    query: &TableQuery,
    params: &Params,
    dialect: Dialect,
    time_zone: Tz,
) -> Result<(String, Params), DataError> {
    let mut builder = Builder { query, params, dialect, time_zone, values: Params::new() };
    let sql = builder.select()?;
    Ok((sql, builder.values))
}

struct Builder<'q> {
    query: &'q TableQuery,
    params: &'q Params,
    dialect: Dialect,
    time_zone: Tz,
    values: Params,
}

impl Builder<'_> {
    fn select(&mut self) -> Result<String, DataError> {
        let query = self.query;
        if query.tables.is_empty() {
            return Err(invalid("no table has been chosen"));
        }
        if query.columns.is_empty() {
            return Err(invalid("no columns have been chosen"));
        }
        for (i, table) in query.tables.iter().enumerate() {
            if query.tables[..i].iter().any(|t| t.id == table.id) {
                return Err(invalid("two tables have the same id"));
            }
        }
        let mut columns = Vec::new();
        for (i, column) in query.columns.iter().enumerate() {
            let name = &column.name;
            if name.trim().is_empty() || name.len() > MAX_NAME {
                return Err(DataError::Invalid(format!(
                    "the column name \"{name}\" must have 1 to {MAX_NAME} characters"
                )));
            }
            if query.columns[..i].iter().any(|c| c.name.to_lowercase() == name.to_lowercase()) {
                return Err(DataError::Invalid(format!("two columns are called \"{name}\"")));
            }
            columns.push(format!("{} AS {}", self.column(&column.from)?, self.quote(name)?));
        }
        let distinct = if query.distinct { "DISTINCT " } else { "" };
        let mut sql = format!("SELECT {distinct}{}\nFROM {}", columns.join(", "), self.table(0)?);
        for i in 1..query.tables.len() {
            sql.push_str(&self.join(i)?);
        }
        let filters = query.filters.iter().map(|f| self.filter(f));
        let filters: Vec<_> =
            filters.collect::<Result<Vec<_>, _>>()?.into_iter().flatten().collect();
        if !filters.is_empty() {
            let filters: Vec<_> = filters.iter().map(|f| format!("({f})")).collect();
            sql.push_str("\nWHERE ");
            sql.push_str(&filters.join(if query.any { " OR " } else { " AND " }));
        }
        let sort = query.sort.iter().map(|s| {
            if query.distinct && !query.columns.iter().any(|c| c.from == s.by) {
                return Err(DataError::Invalid(format!(
                    "to leave out repeated rows, sort only by chosen columns, not by \"{}\"",
                    s.by.column
                )));
            }
            // PostgreSQL would put empty values at the other end than the rest.
            let order = match (s.descending, self.dialect) {
                (false, Dialect::Postgres) => " NULLS FIRST",
                (true, Dialect::Postgres) => " DESC NULLS LAST",
                (false, _) => "",
                (true, _) => " DESC",
            };
            Ok(format!("{}{order}", self.column(&s.by)?))
        });
        let sort = sort.collect::<Result<Vec<_>, _>>()?;
        if !sort.is_empty() {
            sql.push_str("\nORDER BY ");
            sql.push_str(&sort.join(", "));
        }
        Ok(sql)
    }

    fn quote(&self, name: &str) -> Result<String, DataError> {
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err(invalid("a table or column name is empty or has unusual characters"));
        }
        Ok(match self.dialect {
            Dialect::Postgres | Dialect::Sqlite => format!("\"{}\"", name.replace('"', "\"\"")),
            Dialect::Mysql => format!("`{}`", name.replace('`', "``")),
            Dialect::Sqlserver => format!("[{}]", name.replace(']', "]]")),
        })
    }

    fn table(&self, index: usize) -> Result<String, DataError> {
        let table = &self.query.tables[index];
        let name = self.quote(&table.name)?;
        Ok(match &table.schema {
            Some(schema) => format!("{}.{name} AS t{index}", self.quote(schema)?),
            None => format!("{name} AS t{index}"),
        })
    }

    /// Always with its table. SQLite reads an unknown quoted name on its own as a text.
    fn column(&self, column: &ColumnRef) -> Result<String, DataError> {
        let table =
            self.query.tables.iter().position(|t| t.id == column.table).ok_or_else(|| {
                DataError::Invalid(format!("the table of column \"{}\" was removed", column.column))
            })?;
        Ok(format!("t{table}.{}", self.quote(&column.column)?))
    }

    fn join(&self, index: usize) -> Result<String, DataError> {
        let table = &self.query.tables[index];
        let join = table.join.as_ref().filter(|j| !j.on.is_empty()).ok_or_else(|| {
            DataError::Invalid(format!("choose how the table \"{}\" is linked", table.name))
        })?;
        let earlier = &self.query.tables[..index];
        let pairs = join.on.iter().map(|pair| {
            if !earlier.iter().any(|t| t.id == pair.to.table) {
                return Err(DataError::Invalid(format!(
                    "the table \"{}\" must be linked to one above it",
                    table.name
                )));
            }
            Ok(format!("t{index}.{} = {}", self.quote(&pair.column)?, self.column(&pair.to)?))
        });
        let pairs = pairs.collect::<Result<Vec<_>, _>>()?.join(" AND ");
        let kind = if join.required { "INNER" } else { "LEFT" };
        Ok(format!("\n{kind} JOIN {} ON {pairs}", self.table(index)?))
    }

    /// `None` if the filter does not apply.
    fn filter(&mut self, filter: &Filter) -> Result<Option<String>, DataError> {
        let column = self.column(&filter.of)?;
        match filter.test {
            Test::Empty => return Ok(Some(format!("{column} IS NULL"))),
            Test::NotEmpty => return Ok(Some(format!("{column} IS NOT NULL"))),
            _ => {}
        }
        let values = self.operand(filter)?;
        let several = matches!(filter.test, Test::OneOf | Test::NotOneOf);
        let values = match values {
            ParamValue::One(value) => vec![value],
            ParamValue::Many(values) if several => values,
            ParamValue::Many(_) => {
                return Err(DataError::Invalid(format!(
                    "the filter on \"{}\" gets a list of values; choose \"is one of\"",
                    filter.of.column
                )));
            }
        };
        let is_blank =
            |v: &Value| v.is_null() || matches!(v, Value::Text(t) if t.trim().is_empty());
        if filter.optional && values.iter().all(is_blank) {
            return Ok(None);
        }
        // An empty line in a list is not a value.
        let is_value = |v: &&Value| if several { !is_blank(v) } else { !v.is_null() };
        let values = values.iter().filter(is_value).map(|v| fit(filter, v));
        let values = values.collect::<Result<Vec<_>, _>>()?;
        let negative = matches!(filter.test, Test::IsNot | Test::NotOneOf);
        if values.is_empty() {
            // Nothing equals a missing value, and nothing is left out by an empty list.
            let all = filter.test == Test::NotOneOf;
            return Ok(Some(if all { "1 = 1" } else { "1 = 0" }.into()));
        }
        let test = self.compare(filter, &column, values)?;
        // Comparing with an empty column is neither true nor false, so it would be left out.
        Ok(Some(if negative { format!("NOT ({test}) OR {column} IS NULL") } else { test }))
    }

    /// For the negative tests, the opposite.
    fn compare(
        &mut self,
        filter: &Filter,
        column: &str,
        mut values: Vec<Value>,
    ) -> Result<String, DataError> {
        // In SQLite, dates are texts with or without a time.
        let has_time = filter.data_type == DataType::DateTime
            || (filter.data_type == DataType::Date && self.dialect == Dialect::Sqlite);
        let column = match (filter.data_type, self.dialect) {
            // Also for a uuid or an enum, which cannot be compared with a text.
            (DataType::Text, Dialect::Postgres) => format!("{column}::text"),
            // A column without a type, such as a count in a view, can hold numbers. SQLite
            // never finds those equal to a text.
            (DataType::Text, Dialect::Sqlite) => format!("CAST({column} AS TEXT)"),
            // Whatever its notation. Days are compared as written, to allow using an index.
            (DataType::DateTime, Dialect::Sqlite)
                if values.iter().any(|v| matches!(v, Value::DateTime(_))) =>
            {
                format!("datetime({column})")
            }
            _ => column.to_owned(),
        };
        let several = matches!(filter.test, Test::OneOf | Test::NotOneOf);
        if several && !(has_time && values.iter().any(|v| matches!(v, Value::Date(_)))) {
            values.dedup();
            let name = self.add(filter, ParamValue::Many(values))?;
            return Ok(match self.dialect {
                Dialect::Postgres => format!("{column} = ANY(:{name})"),
                Dialect::Sqlite => format!("{column} IN (SELECT value FROM json_each(:{name}))"),
                Dialect::Mysql | Dialect::Sqlserver => format!("{column} IN (:{name})"),
            });
        }
        let tests = values.into_iter().map(|value| match value {
            Value::Date(day) if has_time => {
                let next = day.checked_add_days(Days::new(1));
                let next = next.ok_or_else(|| invalid("the date is out of range"))?;
                let mut side = |sign, day| {
                    let name = self.add(filter, ParamValue::One(Value::Date(day)))?;
                    Ok::<_, DataError>(format!("{column} {sign} :{name}"))
                };
                Ok(match filter.test {
                    Test::AtLeast => side(">=", day)?,
                    Test::LessThan => side("<", day)?,
                    Test::MoreThan => side(">=", next)?,
                    Test::AtMost => side("<", next)?,
                    _ => format!("({} AND {})", side(">=", day)?, side("<", next)?),
                })
            }
            value => {
                let sign = match filter.test {
                    Test::Contains | Test::StartsWith => {
                        return self.like(filter, &column, &value);
                    }
                    Test::AtLeast => ">=",
                    Test::LessThan => "<",
                    Test::MoreThan => ">",
                    Test::AtMost => "<=",
                    _ => "=",
                };
                let name = self.add(filter, ParamValue::One(value))?;
                Ok(format!("{column} {sign} :{name}"))
            }
        });
        Ok(tests.collect::<Result<Vec<_>, DataError>>()?.join(" OR "))
    }

    fn like(&mut self, filter: &Filter, column: &str, value: &Value) -> Result<String, DataError> {
        if filter.data_type != DataType::Text {
            return Err(DataError::Invalid(format!(
                "\"{}\" does not hold text, so it cannot contain any",
                filter.of.column
            )));
        }
        let mut pattern = String::new();
        if filter.test == Test::Contains {
            pattern.push('%');
        }
        for c in value.to_plain_text().chars() {
            if matches!(c, '%' | '_' | '!') || (c == '[' && self.dialect == Dialect::Sqlserver) {
                pattern.push('!');
            }
            pattern.push(c);
        }
        pattern.push('%');
        // The other databases ignore upper and lower case here, or the collation decides.
        let like = if self.dialect == Dialect::Postgres { "ILIKE" } else { "LIKE" };
        let name = self.add(filter, ParamValue::One(Value::Text(pattern.into())))?;
        Ok(format!("{column} {like} :{name} ESCAPE '!'"))
    }

    fn operand(&self, filter: &Filter) -> Result<ParamValue, DataError> {
        let column = &filter.of.column;
        match &filter.value {
            Some(Operand::Parameter(name)) => match self.params.get(name) {
                Some(param) => Ok(param.value.clone()),
                None => Err(DataError::Invalid(format!(
                    "the filter on \"{column}\" uses \"{name}\", which is not a parameter"
                ))),
            },
            Some(Operand::Fixed(serde_json::Value::Array(items))) => {
                let items = items.iter().map(Value::from_json).collect::<Result<_, _>>();
                Ok(ParamValue::Many(items.map_err(DataError::Invalid)?))
            }
            Some(Operand::Fixed(value)) => {
                Ok(ParamValue::One(Value::from_json(value).map_err(DataError::Invalid)?))
            }
            None => Err(DataError::Invalid(format!("the filter on \"{column}\" has no value"))),
        }
    }

    /// Keeps a value for the database and returns the name that stands for it.
    fn add(&mut self, filter: &Filter, value: ParamValue) -> Result<String, DataError> {
        // SQL Server takes a time without a zone for UTC when it compares it with one that
        // has a zone. The others know the zone of the report.
        let to_utc = filter.zoned && self.dialect == Dialect::Sqlserver;
        let convert = |value: Value| {
            let local = match &value {
                Value::Date(d) if to_utc => d.and_time(NaiveTime::MIN),
                Value::DateTime(t) if to_utc => *t,
                _ => return Ok(value),
            };
            utc(local, self.time_zone).map(Value::DateTime)
        };
        let value = match value {
            ParamValue::One(value) => ParamValue::One(convert(value)?),
            ParamValue::Many(values) => {
                ParamValue::Many(values.into_iter().map(convert).collect::<Result<_, _>>()?)
            }
        };
        let types = match &value {
            ParamValue::One(value) => std::slice::from_ref(value),
            ParamValue::Many(values) => values,
        };
        let mut types = types.iter().filter_map(Value::data_type);
        let first = types.next().unwrap_or(filter.data_type);
        // A list has one type. Only whole numbers and decimals can be mixed in it.
        let data_type = if types.any(|t| t != first) { DataType::Decimal } else { first };
        let value = match value {
            ParamValue::Many(values) => {
                let convert = |v: Value| v.convert(data_type).ok_or_else(|| unfit(filter, &v));
                ParamValue::Many(values.into_iter().map(convert).collect::<Result<_, _>>()?)
            }
            one => one,
        };
        let name = format!("v{}", self.values.len());
        self.values.insert(name.clone(), Param { data_type, value });
        Ok(name)
    }
}

/// The value in a type the column can be compared with.
fn fit(filter: &Filter, value: &Value) -> Result<Value, DataError> {
    let number = |v: &Value| v.as_decimal().is_some();
    let fitting = match (filter.data_type, value) {
        // Stays a day, to be compared as a whole.
        (DataType::DateTime, Value::Date(_)) => Some(value.clone()),
        // So that a typed day means all of it.
        (DataType::DateTime, Value::Text(t)) if t.trim().len() == 10 => {
            value.convert(DataType::Date)
        }
        // A column of whole numbers can be compared with 1.5.
        (DataType::Integer, Value::Decimal(_)) => Some(value.clone()),
        (DataType::Integer, Value::Text(_)) => {
            value.convert(DataType::Integer).or_else(|| value.convert(DataType::Decimal))
        }
        (DataType::Decimal, v) if number(v) => Some(v.clone()),
        (to, v) => v.convert(to),
    };
    fitting.filter(|v| !v.is_null()).ok_or_else(|| unfit(filter, value))
}

fn unfit(filter: &Filter, value: &Value) -> DataError {
    DataError::Invalid(format!(
        "\"{}\" cannot be compared with \"{}\"",
        value.to_plain_text(),
        filter.of.column
    ))
}

fn utc(local: NaiveDateTime, zone: Tz) -> Result<NaiveDateTime, DataError> {
    // When the clocks go forward, an hour is missing. The first moment after it counts.
    let steps = (0..=8).filter_map(|q| local.checked_add_signed(chrono::Duration::minutes(15 * q)));
    let mut found = steps.filter_map(|t| zone.from_local_datetime(&t).earliest());
    let found = found.next().ok_or_else(|| invalid("the date is out of range"))?;
    Ok(found.with_timezone(&Utc).naive_utc())
}

fn invalid(message: &str) -> DataError {
    DataError::Invalid(message.into())
}
