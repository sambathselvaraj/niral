//! Queries: SSRS names a parameter `@name`, and Niral `:name`.

/// Replaces the parameters listed in `names`, each written with its `@` or `:`. Anything
/// else that starts with `@` is a variable of the query itself.
pub fn rename(sql: &str, names: &[(String, String)]) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut rest = sql;
    while let Some(c) = rest.chars().next() {
        let length = match c {
            '\'' | '"' => quoted(rest, c),
            '[' => quoted(rest, ']'),
            '-' if rest.starts_with("--") => rest.find('\n').unwrap_or(rest.len()),
            '/' if rest.starts_with("/*") => comment(rest),
            '@' | ':' => {
                let marks = rest.len() - rest.trim_start_matches(c).len();
                let word = rest[marks..].find(|c: char| !is_word(c)).unwrap_or(rest.len() - marks);
                let end = marks + word;
                let found = names.iter().find(|(n, _)| n.eq_ignore_ascii_case(&rest[..end]));
                if let Some((_, new)) = found {
                    out.push(':');
                    out.push_str(new);
                    rest = &rest[end..];
                    continue;
                }
                end
            }
            c if is_word(c) => rest.find(|c: char| !is_word(c)).unwrap_or(rest.len()),
            c => c.len_utf8(),
        };
        out.push_str(&rest[..length]);
        rest = &rest[length..];
    }
    out
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$' | '#')
}

/// Length of a quoted part, in which a doubled quote stands for one.
fn quoted(text: &str, end: char) -> usize {
    let mut at = 1;
    while let Some(i) = text[at..].find(end) {
        at += i + 1;
        if !text[at..].starts_with(end) {
            return at;
        }
        at += 1;
    }
    text.len()
}

/// Length of a comment. In Transact-SQL they can be nested.
fn comment(text: &str) -> usize {
    let mut depth = 0;
    let mut at = 0;
    while at < text.len() {
        if text[at..].starts_with("/*") {
            depth += 1;
            at += 2;
        } else if text[at..].starts_with("*/") {
            depth -= 1;
            at += 2;
            if depth == 0 {
                return at;
            }
        } else {
            at += text[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    text.len()
}

/// Runs a stored procedure with the parameters by name.
pub fn procedure(name: &str, parameters: &[(String, String)]) -> String {
    let name = name.trim();
    // A name with a space in it needs brackets, unless it has them already.
    let name = if name.contains(char::is_whitespace) && !name.contains('[') {
        name.split('.').map(|part| format!("[{part}]")).collect::<Vec<_>>().join(".")
    } else {
        name.to_owned()
    };
    let list: Vec<_> = parameters.iter().map(|(from, to)| format!("{from} = :{to}")).collect();
    format!("EXEC {name} {}", list.join(", ")).trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_parameters_are_renamed() {
        let names = [("@Year".into(), "Year".into()), ("@r".into(), "Region".into())];
        for (from, to) in [
            ("a = @Year", "a = :Year"),
            ("a = @year AND b IN (@r)", "a = :Year AND b IN (:Region)"),
            ("@Year2 @@Year x@r", "@Year2 @@Year x:Region"),
            ("'@Year' \"@r\" [a@r] -- @r\n@r", "'@Year' \"@r\" [a@r] -- @r\n:Region"),
            ("'it''s @r' @r", "'it''s @r' :Region"),
            ("/* @r /* @r */ @r */ @r", "/* @r /* @r */ @r */ :Region"),
            ("DECLARE @x int = @Year; SELECT @x", "DECLARE @x int = :Year; SELECT @x"),
            ("'open @r", "'open @r"),
            ("é@r", "é:Region"),
        ] {
            assert_eq!(rename(from, &names), to, "{from}");
        }
        assert_eq!(rename("a = :P", &[(":p".into(), "P".into())]), "a = :P");
    }

    #[test]
    fn procedures() {
        let parameters = [("@Year".into(), "Year".into()), ("@r".into(), "Region".into())];
        assert_eq!(
            procedure("dbo.Sales", &parameters),
            "EXEC dbo.Sales @Year = :Year, @r = :Region"
        );
        assert_eq!(procedure("dbo.My Sales", &[]), "EXEC [dbo].[My Sales]");
    }
}
