//! A light pass over expression source, before Rhai parses it.
//!
//! Aggregates need their argument unevaluated, so they are Rhai custom syntax. A custom
//! syntax keyword is reserved everywhere, which would break `fields.count` and
//! `let count = 1`. This pass therefore renames only real aggregate calls, `count(`, to a
//! private keyword, and remembers the shifts so that error positions stay correct.

pub(super) const PREFIX: &str = "__agg_";

pub(super) const KEYWORDS: [&str; 11] = [
    "sum",
    "avg",
    "min",
    "max",
    "count",
    "count_distinct",
    "first",
    "last",
    "running_sum",
    "row_number",
    "lookup",
];

#[derive(Debug, Default)]
pub(crate) struct Scanned {
    pub source: String,
    /// Line and column, in the rewritten source, just after each inserted prefix.
    shifts: Vec<(usize, usize)>,
    pub uses_page: bool,
    /// Whether the result depends on rows. `row_number` only counts them.
    pub uses_data: bool,
    /// The fields it names, each once.
    pub fields: Vec<String>,
    /// The first aggregate it calls.
    pub aggregate: Option<String>,
}

impl Scanned {
    fn name_field(&mut self, name: &str) {
        if !self.fields.iter().any(|f| f == name) {
            self.fields.push(name.to_owned());
        }
    }

    /// Maps a one-based column of the rewritten source back to the original.
    pub fn original_column(&self, line: usize, column: usize) -> usize {
        let before = self.shifts.iter().filter(|(l, after)| *l == line && *after <= column).count();
        column.saturating_sub(before * PREFIX.len()).max(1)
    }
}

enum Mode {
    /// Code nested in a template string, with the number of open braces.
    Code(usize),
    Template,
}

pub(super) fn scan(source: &str) -> Scanned {
    let chars: Vec<char> = source.chars().collect();
    let mut out = Scanned::default();
    let mut modes = vec![Mode::Code(0)];
    let (mut line, mut column) = (1, 1);
    let mut i = 0;
    // The last two tokens that matter for context: an identifier, or a single symbol.
    let mut previous = [String::new(), String::new()];

    let copy = |out: &mut Scanned, line: &mut usize, column: &mut usize, text: &[char]| {
        for &c in text {
            out.source.push(c);
            if c == '\n' {
                *line += 1;
                *column = 1;
            } else {
                *column += 1;
            }
        }
    };

    while i < chars.len() {
        let c = chars[i];
        if matches!(modes.last(), Some(Mode::Template)) {
            let len = match (c, chars.get(i + 1)) {
                ('`', _) => {
                    modes.pop();
                    1
                }
                ('$', Some('{')) => {
                    modes.push(Mode::Code(0));
                    2
                }
                _ => 1,
            };
            copy(&mut out, &mut line, &mut column, &chars[i..i + len]);
            i += len;
            continue;
        }

        let end = token_end(&chars, i);
        let token = &chars[i..end];
        if c.is_alphabetic() || c == '_' {
            let word: String = token.iter().collect();
            let after_dot = previous[1] == "." && previous[0] != ".";
            let called = chars[end..].iter().find(|c| !c.is_whitespace()) == Some(&'(');
            if called && !after_dot && KEYWORDS.contains(&word.as_str()) {
                out.source.push_str(PREFIX);
                column += PREFIX.len();
                out.shifts.push((line, column));
                if word != "row_number" {
                    out.uses_data = true;
                    out.aggregate.get_or_insert_with(|| word.clone());
                }
            }
            out.uses_data |= matches!(word.as_str(), "fields" | "outer") && !after_dot;
            if after_dot && matches!(previous[0].as_str(), "fields" | "outer") {
                out.name_field(&word);
            }
            if after_dot && matches!(word.as_str(), "page" | "total_pages") {
                out.uses_page |= previous[0] == "globals.";
            }
            previous = [std::mem::take(&mut previous[1]), word];
        } else if !c.is_whitespace() && !is_comment(&chars, i) {
            if c == '"' && matches!(previous[0].as_str(), "fields" | "outer") && previous[1] == "["
            {
                out.name_field(token.iter().collect::<String>().trim_matches('"'));
            }
            let nested = modes.len() > 1;
            match (c, modes.last_mut()) {
                ('`', _) => modes.push(Mode::Template),
                ('{', Some(Mode::Code(depth))) => *depth += 1,
                ('}', Some(Mode::Code(0))) if nested => {
                    modes.pop();
                }
                ('}', Some(Mode::Code(depth))) => *depth = depth.saturating_sub(1),
                _ => {}
            }
            let before = std::mem::take(&mut previous[1]);
            // Keep `globals.` together, so that the word after it can be recognised.
            previous = if c == '.' && before == "globals" {
                ["globals.".into(), ".".into()]
            } else {
                [before, c.to_string()]
            };
        }
        copy(&mut out, &mut line, &mut column, token);
        i = end;
    }
    out
}

#[derive(Default)]
pub(crate) struct Functions {
    /// Name and text, with the comment right above it.
    pub found: Vec<(String, String)>,
    /// Whether the script has anything else that is not a comment.
    pub other_code: bool,
}

/// The functions written at the top level of a script.
pub(crate) fn functions(source: &str) -> Functions {
    let chars: Vec<char> = source.chars().collect();
    let mut out = Functions::default();
    let mut modes = vec![Mode::Code(0)];
    // Where the function starts, once there is one, and its name.
    let mut current: Option<(usize, String)> = None;
    // The start of a comment or `private` that belongs to what comes next.
    let mut lead: Option<usize> = None;
    let (mut line_breaks, mut i) = (0, 0);
    while i < chars.len() {
        let c = chars[i];
        if matches!(modes.last(), Some(Mode::Template)) {
            i += match (c, chars.get(i + 1)) {
                ('`', _) => {
                    modes.pop();
                    1
                }
                ('$', Some('{')) => {
                    modes.push(Mode::Code(0));
                    2
                }
                _ => 1,
            };
            continue;
        }
        let end = token_end(&chars, i);
        if c.is_whitespace() {
            line_breaks += usize::from(c == '\n');
            if line_breaks > 1 {
                lead = None;
            }
            i = end;
            continue;
        }
        line_breaks = 0;
        let word: String = chars[i..end].iter().collect();
        let nested = modes.len() > 1;
        let outside = !nested && matches!(modes[0], Mode::Code(0));
        if outside && current.is_none() {
            if is_comment(&chars, i) || word == "private" {
                lead.get_or_insert(i);
            } else if word == "fn" {
                current = Some((lead.take().unwrap_or(i), String::new()));
            } else {
                lead = None;
                out.other_code = true;
            }
        } else if let Some((_, name)) = &mut current
            && name.is_empty()
            && !is_comment(&chars, i)
        {
            *name = word;
        }
        match (c, modes.last_mut()) {
            ('`', _) => modes.push(Mode::Template),
            ('{', Some(Mode::Code(depth))) => *depth += 1,
            ('}', Some(Mode::Code(0))) if nested => {
                modes.pop();
            }
            ('}', Some(Mode::Code(depth))) => {
                *depth = depth.saturating_sub(1);
                if *depth == 0
                    && !nested
                    && let Some((start, name)) = current.take()
                {
                    out.found.push((name, chars[start..end].iter().collect()));
                }
            }
            _ => {}
        }
        i = end;
    }
    out
}

fn is_comment(chars: &[char], i: usize) -> bool {
    chars[i] == '/' && matches!(chars.get(i + 1), Some('/' | '*'))
}

/// The end of the word, string, comment or single symbol starting at `i`.
fn token_end(chars: &[char], i: usize) -> usize {
    let len = chars.len();
    let c = chars[i];
    if c.is_alphanumeric() || c == '_' {
        return (i..len).find(|&j| !(chars[j].is_alphanumeric() || chars[j] == '_')).unwrap_or(len);
    }
    if c == '"' || c == '\'' {
        let mut j = i + 1;
        while j < len && chars[j] != c {
            j += if chars[j] == '\\' { 2 } else { 1 };
        }
        return (j + 1).min(len);
    }
    if c == '#' {
        let hashes = chars[i..].iter().take_while(|c| **c == '#').count();
        if chars.get(i + hashes) == Some(&'"') {
            let close: Vec<char> =
                std::iter::once('"').chain(std::iter::repeat_n('#', hashes)).collect();
            return (i + hashes + 1..len)
                .find(|&j| chars[j..].starts_with(&close))
                .map_or(len, |j| j + close.len());
        }
    }
    if is_comment(chars, i) {
        if chars[i + 1] == '/' {
            return (i..len).find(|&j| chars[j] == '\n').unwrap_or(len);
        }
        let (mut j, mut depth) = (i + 2, 1);
        while j < len && depth > 0 {
            match (chars[j], chars.get(j + 1)) {
                ('/', Some('*')) => {
                    depth += 1;
                    j += 2;
                }
                ('*', Some('/')) => {
                    depth -= 1;
                    j += 2;
                }
                _ => j += 1,
            }
        }
        return j.min(len);
    }
    i + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renames_only_calls() {
        for (source, expected) in [
            ("sum(fields.count)", "__agg_sum(fields.count)"),
            ("fields.count + count ()", "fields.count + __agg_count ()"),
            ("let first = 1; first", "let first = 1; first"),
            ("[1].count()", "[1].count()"),
            ("for i in 0..count() {}", "for i in 0..__agg_count() {}"),
            ("\"sum(\" + 'x'", "\"sum(\" + 'x'"),
            ("\"\\\"sum(\"", "\"\\\"sum(\""),
            ("#\"sum(\"# + sum(1)", "#\"sum(\"# + __agg_sum(1)"),
            ("// sum(1)\nsum(1)", "// sum(1)\n__agg_sum(1)"),
            ("/* sum( /* x */ sum( */ 1", "/* sum( /* x */ sum( */ 1"),
            (
                "`sum(${sum(1)} sum(${ #{a: 1} } sum(`",
                "`sum(${__agg_sum(1)} sum(${ #{a: 1} } sum(`",
            ),
            ("summary(1)", "summary(1)"),
        ] {
            assert_eq!(scan(source).source, expected);
        }
    }

    #[test]
    fn takes_functions_out() {
        let source = "// not this\n\n// Net.\n// Two lines.\nfn net(a) { `${ #{x: a} } }` }\n\
            let x = if true { 1 };\nprivate fn b() { \"}\" /* } */ }\nfn c() {}";
        let Functions { found, other_code } = functions(source);
        assert!(other_code);
        assert!(!functions("// a\n\nfn a() { 1 }\n/* b */").other_code);
        let names: Vec<_> = found.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["net", "b", "c"]);
        assert_eq!(found[0].1, "// Net.\n// Two lines.\nfn net(a) { `${ #{x: a} } }` }");
        assert_eq!(found[1].1, "private fn b() { \"}\" /* } */ }");
    }

    #[test]
    fn finds_page_use() {
        assert!(scan("globals.page").uses_page);
        assert!(scan("`${globals.total_pages}`").uses_page);
        assert!(!scan("fields.page").uses_page);
        assert!(!scan("globals.run_at").uses_page);
        assert!(!scan("\"globals.page\"").uses_page);
    }

    #[test]
    fn maps_positions() {
        // `1 + sum(x) + sum(y)`: `x` is column 9 and `y` is column 18.
        let scanned = scan("1 + sum(x) + sum(y)");
        let column = |needle: &str| scanned.source.find(needle).unwrap() + 1;
        assert_eq!(scanned.original_column(1, 1), 1);
        assert_eq!(scanned.original_column(1, column("__agg")), 5);
        assert_eq!(scanned.original_column(1, column("x")), 9);
        assert_eq!(scanned.original_column(1, column("y")), 18);
        assert_eq!(scanned.original_column(2, 4), 4);
    }
}
