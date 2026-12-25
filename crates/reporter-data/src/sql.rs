//! Finds `:name` parameters in SQL and replaces them with placeholders. Values
//! never become part of the SQL text.

use crate::{DataError, Dialect, Param, Params};
use reporter_engine::ParamValue;
use reporter_engine::model::DataType;
use reporter_engine::value::Value;

/// Rewritten SQL, and the value for each placeholder in order.
#[derive(Debug, PartialEq)]
pub(crate) struct Bound<T> {
    pub sql: String,
    pub values: Vec<T>,
}

/// For databases that number their placeholders and take a list as one value.
pub(crate) fn bind<'p>(
    sql: &str,
    params: &'p Params,
    dialect: Dialect,
) -> Result<Bound<&'p Param>, DataError> {
    let sign = if dialect == Dialect::Postgres { '$' } else { '?' };
    let mut names: Vec<&str> = Vec::new();
    let mut values = Vec::new();
    let sql = rewrite(sql, dialect, |name| {
        let index = match names.iter().position(|n| *n == name) {
            Some(index) => index,
            None => {
                values.push(find(params, name)?);
                names.push(name);
                names.len() - 1
            }
        };
        Ok(format!("{sign}{}", index + 1))
    })?;
    Ok(Bound { sql, values })
}

/// For databases without lists. Each value of a list gets a placeholder, for `IN (:name)`.
pub(crate) fn bind_each<'p>(
    sql: &str,
    params: &'p Params,
    dialect: Dialect,
) -> Result<Bound<(DataType, &'p Value)>, DataError> {
    // The protocols allow 65,535 and 2,100. SQL Server uses two for the query itself.
    let most = if dialect == Dialect::Mysql { 65_535 } else { 2_098 };
    let mut values = Vec::new();
    // Used again where possible. Otherwise SQL Server would not see that an expression in
    // GROUP BY is the same as the selected one.
    let mut placed: Vec<(&str, String)> = Vec::new();
    let sql = rewrite(sql, dialect, |name| {
        if let Some((_, places)) = placed.iter().find(|(n, _)| *n == name) {
            return Ok(places.clone());
        }
        let param = find(params, name)?;
        let all = match &param.value {
            ParamValue::One(value) => std::slice::from_ref(value),
            ParamValue::Many(values) => values,
        };
        if all.is_empty() {
            return Ok(no_values(param.data_type, dialect));
        }
        let places = all.iter().map(|value| {
            values.push((param.data_type, value));
            match dialect {
                Dialect::Mysql => "?".to_owned(),
                _ => format!("@P{}", values.len()),
            }
        });
        let places = places.collect::<Vec<_>>().join(", ");
        if values.len() > most {
            return Err(DataError::Invalid(format!(
                "the query has more than {most} parameter values; choose fewer"
            )));
        }
        if dialect == Dialect::Sqlserver {
            placed.push((name, places.clone()));
        }
        Ok(places)
    })?;
    Ok(Bound { sql, values })
}

/// A query without rows. `NOT IN (NULL)` would never be true, but nothing is in an empty list.
fn no_values(data_type: DataType, dialect: Dialect) -> String {
    if dialect == Dialect::Mysql {
        return "SELECT NULL FROM DUAL WHERE FALSE".into();
    }
    // Without the right type, the other side of the comparison would be converted.
    let name = match data_type {
        DataType::Text => "nvarchar(1)",
        DataType::Integer => "bigint",
        DataType::Decimal => "decimal(38, 10)",
        DataType::Boolean => "bit",
        DataType::Date => "date",
        DataType::DateTime => "datetime2",
    };
    format!("SELECT CAST(NULL AS {name}) WHERE 1 = 0")
}

fn find<'p>(params: &'p Params, name: &str) -> Result<&'p Param, DataError> {
    params.get(name).ok_or_else(|| {
        DataError::Invalid(format!("the query uses :{name}, which is not a parameter"))
    })
}

/// The parameters a query refers to, in order of appearance.
pub fn query_parameters(sql: &str, dialect: Dialect) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    // Nothing here can fail.
    let _ = rewrite(sql, dialect, |name| {
        if !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
        Ok(String::new())
    });
    names
}

/// Replaces each `:name` with what `place` returns for it.
fn rewrite<'s>(
    sql: &'s str,
    dialect: Dialect,
    mut place: impl FnMut(&'s str) -> Result<String, DataError>,
) -> Result<String, DataError> {
    let mut out = String::with_capacity(sql.len());
    let mut at = 0;
    while at < sql.len() {
        let rest = &sql[at..];
        let skip = skipped(rest, &sql[..at], dialect);
        if skip > 0 {
            out.push_str(&rest[..skip]);
            at += skip;
            continue;
        }
        let name = rest.strip_prefix(':').map(identifier).unwrap_or_default();
        if name.is_empty() {
            let len = rest.chars().next().map_or(1, char::len_utf8);
            out.push_str(&rest[..len]);
            at += len;
            continue;
        }
        out.push_str(&place(name)?);
        at += name.len() + 1;
    }
    Ok(out)
}

fn identifier(text: &str) -> &str {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    if !text.starts_with(|c: char| c.is_alphabetic() || c == '_') {
        return "";
    }
    &text[..text.find(|c| !is_word(c)).unwrap_or(text.len())]
}

/// Length of the string, comment, quoted name, cast or word at the start of `rest`, or 0.
fn skipped(rest: &str, before: &str, dialect: Dialect) -> usize {
    let postgres = dialect == Dialect::Postgres;
    let mysql = dialect == Dialect::Mysql;
    let sqlserver = dialect == Dialect::Sqlserver;
    let first = rest.chars().next().unwrap_or(' ');
    match first {
        '\'' => {
            // In PostgreSQL, only E'...' strings give the backslash a meaning.
            let mut previous = before.chars().rev();
            let escapes = postgres
                && matches!(previous.next(), Some('e' | 'E'))
                && !previous.next().is_some_and(|c| c.is_alphanumeric() || c == '_');
            quoted(rest, '\'', escapes || mysql)
        }
        '"' => quoted(rest, '"', mysql),
        '`' if !postgres => quoted(rest, '`', false),
        '[' if sqlserver => quoted(rest, ']', false),
        '[' if dialect == Dialect::Sqlite => rest.find(']').map_or(rest.len(), |i| i + 1),
        // MySQL reads 1--1 as a subtraction.
        '-' if rest.starts_with("--")
            && (!mysql || rest[2..].chars().next().is_none_or(char::is_whitespace)) =>
        {
            line(rest)
        }
        '#' if mysql => line(rest),
        '/' if rest.starts_with("/*") => comment(rest, postgres || sqlserver),
        ':' if rest.starts_with("::") => 2,
        '$' if postgres => dollar_quoted(rest),
        // A whole word, so that a `$` or `E` inside one is not mistaken for a quote. The
        // E of an E-string is left for the next step to see.
        c if c.is_alphanumeric() || c == '_' => rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .unwrap_or(rest.len()),
        _ => 0,
    }
}

fn line(rest: &str) -> usize {
    rest.find('\n').unwrap_or(rest.len())
}

fn quoted(rest: &str, quote: char, escapes: bool) -> usize {
    let mut chars = rest.char_indices().skip(1).peekable();
    while let Some((i, c)) = chars.next() {
        if c == '\\' && escapes {
            chars.next();
        } else if c == quote {
            if chars.peek().is_some_and(|(_, next)| *next == quote) {
                chars.next();
            } else {
                return i + quote.len_utf8();
            }
        }
    }
    rest.len()
}

fn comment(rest: &str, nested: bool) -> usize {
    let mut depth = 0;
    let mut at = 0;
    while at < rest.len() {
        if rest[at..].starts_with("/*") && (nested || depth == 0) {
            depth += 1;
            at += 2;
        } else if rest[at..].starts_with("*/") {
            depth -= 1;
            at += 2;
            if depth == 0 {
                return at;
            }
        } else {
            at += rest[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    rest.len()
}

fn dollar_quoted(rest: &str) -> usize {
    let tag = identifier(&rest[1..]);
    let open = tag.len() + 2;
    if !rest[tag.len() + 1..].starts_with('$') {
        return 0;
    }
    let mark = &rest[..open];
    rest[open..].find(mark).map_or(rest.len(), |i| open + i + open)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(dialect: Dialect, cases: &[(&str, &str, usize)]) {
        let one = |n| Param { data_type: DataType::Integer, value: ParamValue::One(Value::Int(n)) };
        let params = Params::from([("a".into(), one(1)), ("b_2".into(), one(2))]);
        for (sql, expected, count) in cases {
            let bound = bind(sql, &params, dialect).unwrap();
            assert_eq!((bound.sql.as_str(), bound.values.len()), (*expected, *count), "{sql}");
        }
    }

    #[test]
    fn postgres() {
        check(
            Dialect::Postgres,
            &[
                ("x = :a and y = :b_2 or z = :a", "x = $1 and y = $2 or z = $1", 2),
                (":a::uuid, x::text, '12:30'::time", "$1::uuid, x::text, '12:30'::time", 1),
                ("':a' || :a", "':a' || $1", 1),
                ("'it''s :a' || :a", "'it''s :a' || $1", 1),
                (r"'\' || :a || '\'", r"'\' || $1 || '\'", 1),
                (r"E'\' :a' || :a", r"E'\' :a' || $1", 1),
                (r"date'\' = :a", r"date'\' = $1", 1),
                ("\"odd:a\" = :a", "\"odd:a\" = $1", 1),
                ("-- :a\n:a", "-- :a\n$1", 1),
                ("/* :a /* :a */ :a */ :a", "/* :a /* :a */ :a */ $1", 1),
                ("$$ :a $$ || $t$ :a $$ $t$ || :a", "$$ :a $$ || $t$ :a $$ $t$ || $1", 1),
                ("xs[1:2] = ANY(:a)", "xs[1:2] = ANY($1)", 1),
                ("a := 1, é = :a", "a := 1, é = $1", 1),
                ("'unclosed :a", "'unclosed :a", 0),
            ],
        );
    }

    #[test]
    fn sqlite() {
        check(
            Dialect::Sqlite,
            &[
                ("[c:a] = :a and `d:a` = :b_2", "[c:a] = ?1 and `d:a` = ?2", 2),
                ("/* /* :a */ :a", "/* /* :a */ ?1", 1),
                (r"E'\' = :a", r"E'\' = ?1", 1),
            ],
        );
    }

    fn check_each(dialect: Dialect, cases: &[(&str, &str, &[i64])]) {
        let param = |value| Param { data_type: DataType::Integer, value };
        let params = Params::from([
            ("a".into(), param(ParamValue::One(Value::Int(1)))),
            ("many".into(), param(ParamValue::Many(vec![Value::Int(2), Value::Int(3)]))),
            ("none".into(), param(ParamValue::Many(vec![]))),
        ]);
        for (sql, expected, values) in cases {
            let bound = bind_each(sql, &params, dialect).unwrap();
            let found: Vec<_> = bound.values.iter().map(|(_, v)| (*v).clone()).collect();
            let values: Vec<_> = values.iter().map(|v| Value::Int(*v)).collect();
            assert_eq!((bound.sql.as_str(), found), (*expected, values), "{sql}");
        }
    }

    #[test]
    fn mysql() {
        check_each(
            Dialect::Mysql,
            &[
                ("x = :a or y = :a", "x = ? or y = ?", &[1, 1]),
                ("x in (:many) and y = :a", "x in (?, ?) and y = ?", &[2, 3, 1]),
                ("x in (:none)", "x in (SELECT NULL FROM DUAL WHERE FALSE)", &[]),
                (r"'it\' :a' = :a", r"'it\' :a' = ?", &[1]),
                (r#""\" :a" = :a"#, r#""\" :a" = ?"#, &[1]),
                ("`a:a` = :a # :a\n+ :a", "`a:a` = ? # :a\n+ ?", &[1, 1]),
                ("1--:a", "1--?", &[1]),
                ("-- :a\n:a --", "-- :a\n? --", &[1]),
                ("/* /* :a */ :a", "/* /* :a */ ?", &[1]),
                ("@x := :a", "@x := ?", &[1]),
            ],
        );
    }

    #[test]
    fn sqlserver() {
        check_each(
            Dialect::Sqlserver,
            &[
                ("x = :a or y = :a", "x = @P1 or y = @P1", &[1]),
                ("x in (:many) or y in (:many)", "x in (@P1, @P2) or y in (@P1, @P2)", &[2, 3]),
                ("x in (:none)", "x in (SELECT CAST(NULL AS bigint) WHERE 1 = 0)", &[]),
                (r"N'\' + :a", r"N'\' + @P1", &[1]),
                ("[a]] :a] = :a", "[a]] :a] = @P1", &[1]),
                ("/* /* :a */ :a */ :a", "/* /* :a */ :a */ @P1", &[1]),
                ("geography::Point(1, :a)", "geography::Point(1, @P1)", &[1]),
                ("--:a\n:a", "--:a\n@P1", &[1]),
            ],
        );
        let value = ParamValue::Many(vec![Value::Int(1); 2_099]);
        let params = Params::from([("a".into(), Param { data_type: DataType::Integer, value })]);
        assert!(bind_each("x in (:a)", &params, Dialect::Sqlserver).is_err());
        assert!(bind_each("x in (:a)", &params, Dialect::Mysql).is_ok());
    }

    #[test]
    fn unknown_parameters_are_refused() {
        let error = bind("select :nope", &Params::new(), Dialect::Postgres).unwrap_err();
        assert!(error.to_string().contains(":nope, which is not a parameter"));
    }
}
