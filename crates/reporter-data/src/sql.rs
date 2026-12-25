//! Finds `:name` parameters in SQL and replaces them with numbered placeholders. Values
//! never become part of the SQL text.

use crate::{DataError, Param, Params};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Dialect {
    Postgres,
    Sqlite,
}

/// Rewritten SQL, and the value for each placeholder in order.
#[derive(Debug, PartialEq)]
pub(crate) struct Bound<'p> {
    pub sql: String,
    pub values: Vec<&'p Param>,
}

pub(crate) fn bind<'p>(
    sql: &str,
    params: &'p Params,
    dialect: Dialect,
) -> Result<Bound<'p>, DataError> {
    let (sql, names) = rewrite(sql, dialect);
    let find = |name: &&str| {
        params.get(*name).ok_or_else(|| {
            DataError::Invalid(format!("the query uses :{name}, which is not a parameter"))
        })
    };
    let values = names.iter().map(find).collect::<Result<_, _>>()?;
    Ok(Bound { sql, values })
}

pub(crate) fn names(sql: &str, dialect: Dialect) -> Vec<String> {
    rewrite(sql, dialect).1.into_iter().map(str::to_owned).collect()
}

fn rewrite(sql: &str, dialect: Dialect) -> (String, Vec<&str>) {
    let mut out = String::with_capacity(sql.len());
    let mut names: Vec<&str> = Vec::new();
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
        let index = names.iter().position(|n| *n == name).unwrap_or_else(|| {
            names.push(name);
            names.len() - 1
        });
        out.push(if dialect == Dialect::Postgres { '$' } else { '?' });
        out.push_str(&(index + 1).to_string());
        at += name.len() + 1;
    }
    (out, names)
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
    let first = rest.chars().next().unwrap_or(' ');
    match first {
        '\'' => {
            // Only E'...' strings give the backslash a meaning.
            let mut previous = before.chars().rev();
            let escapes = postgres
                && matches!(previous.next(), Some('e' | 'E'))
                && !previous.next().is_some_and(|c| c.is_alphanumeric() || c == '_');
            quoted(rest, '\'', escapes)
        }
        '"' => quoted(rest, '"', false),
        '`' if !postgres => quoted(rest, '`', false),
        '[' if !postgres => rest.find(']').map_or(rest.len(), |i| i + 1),
        '-' if rest.starts_with("--") => rest.find('\n').unwrap_or(rest.len()),
        '/' if rest.starts_with("/*") => comment(rest, postgres),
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
    use reporter_engine::ParamValue;
    use reporter_engine::model::DataType;
    use reporter_engine::value::Value;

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

    #[test]
    fn unknown_parameters_are_refused() {
        let error = bind("select :nope", &Params::new(), Dialect::Postgres).unwrap_err();
        assert!(error.to_string().contains(":nope, which is not a parameter"));
    }
}
