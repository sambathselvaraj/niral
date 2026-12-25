//! Reads the Visual Basic expressions of an RDL file.

use rust_decimal::Decimal;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Power,
    Times,
    Divide,
    WholeDivide,
    Mod,
    Plus,
    Minus,
    Join,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Is,
    IsNot,
    Like,
    And,
    Or,
    Xor,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ast {
    Int(i64),
    Num(Decimal),
    Text(String),
    /// The inside of `#1/31/2026#`.
    Date(String),
    Bool(bool),
    Nothing,
    Name(String),
    /// `Fields!Amount`
    Item(String, String),
    Member(Box<Ast>, String),
    Call(Box<Ast>, Vec<Ast>),
    Negate(Box<Ast>),
    Not(Box<Ast>),
    Binary(Op, Box<Ast>, Box<Ast>),
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Value(Ast),
    /// A word that is not in `[brackets]` can be a keyword.
    Word(String, bool),
    Symbol(&'static str),
}

/// More than any person writes, and little enough for the stack.
const MAX_DEPTH: usize = 60;
const MAX_LENGTH: usize = 32_000;

pub fn parse(source: &str) -> Result<Ast, String> {
    if source.len() > MAX_LENGTH {
        return Err("the expression is too long".into());
    }
    let mut parser = Parser { tokens: tokens(source)?, at: 0, depth: 0 };
    let ast = parser.binary(0)?;
    match parser.tokens.get(parser.at) {
        None => Ok(ast),
        Some(_) => Err("the expression could not be read".into()),
    }
}

const SYMBOLS: [&str; 20] = [
    "<>", "<=", ">=", ":=", "+", "-", "*", "/", "\\", "^", "&", "=", "<", ">", "(", ")", ",", ".",
    "!", "?",
];

fn tokens(source: &str) -> Result<Vec<Token>, String> {
    let mut out = Vec::new();
    let mut rest = source;
    while let Some(c) = rest.chars().next() {
        if c.is_whitespace() {
            rest = &rest[c.len_utf8()..];
        } else if c == '\'' {
            rest = rest.find('\n').map_or("", |end| &rest[end..]);
        } else if c == '_' && rest[1..].starts_with(|c: char| c.is_whitespace()) {
            rest = &rest[1..];
        } else if matches!(c, '"' | '\u{201c}' | '\u{201d}') {
            let (text, after) = text(&rest[c.len_utf8()..])?;
            // "a"c is a single character.
            let is_char = after.starts_with(['c', 'C'])
                && !after[1..].starts_with(|c: char| c.is_alphanumeric());
            rest = if is_char { &after[1..] } else { after };
            out.push(Token::Value(Ast::Text(text)));
        } else if c == '#' {
            let end = rest[1..].find('#').ok_or("a date has no closing #")?;
            out.push(Token::Value(Ast::Date(rest[1..=end].trim().into())));
            rest = &rest[end + 2..];
        } else if c.is_ascii_digit()
            || (c == '.' && rest[1..].starts_with(|c: char| c.is_ascii_digit()))
        {
            let (value, after) = number(rest)?;
            out.push(Token::Value(value));
            rest = after;
        } else if c == '[' {
            let end = rest.find(']').ok_or("a name has no closing ]")?;
            out.push(Token::Word(rest[1..end].into(), false));
            rest = &rest[end + 1..];
        } else if c.is_alphabetic() || c == '_' {
            let end = rest.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(rest.len());
            out.push(Token::Word(rest[..end].into(), true));
            rest = &rest[end..];
        } else if let Some(symbol) = SYMBOLS.iter().find(|s| rest.starts_with(**s)) {
            out.push(Token::Symbol(symbol));
            rest = &rest[symbol.len()..];
        } else {
            return Err(format!("\"{c}\" was not expected"));
        }
    }
    Ok(out)
}

/// The rest of a string after its opening quote. A doubled quote stands for one.
fn text(mut rest: &str) -> Result<(String, &str), String> {
    let mut out = String::new();
    loop {
        let end = rest.find('"').ok_or("a text has no closing quote")?;
        out.push_str(&rest[..end]);
        rest = &rest[end + 1..];
        let Some(after) = rest.strip_prefix('"') else { return Ok((out, rest)) };
        out.push('"');
        rest = after;
    }
}

fn number(source: &str) -> Result<(Ast, &str), String> {
    let digits = |s: &str| s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let mut end = digits(source);
    let mut whole = true;
    if source[end..].starts_with('.') && digits(&source[end + 1..]) > 0 {
        end += 1 + digits(&source[end + 1..]);
        whole = false;
    }
    let exponent = source[end..].strip_prefix(['e', 'E']).map(|r| {
        let sign = usize::from(r.starts_with(['+', '-']));
        (1 + sign, digits(&r[sign..]))
    });
    if let Some((before, digits @ 1..)) = exponent {
        end += before + digits;
        whole = false;
    }
    let (text, mut rest) = source.split_at(end);
    // A letter after the number only says how to store it.
    for suffix in ["UL", "US", "UI", "D", "F", "R", "S", "I", "L", "@", "#", "%"] {
        let found = rest.get(..suffix.len()).is_some_and(|s| s.eq_ignore_ascii_case(suffix));
        if found && !rest[suffix.len()..].starts_with(|c: char| c.is_alphanumeric()) {
            rest = &rest[suffix.len()..];
            break;
        }
    }
    let bad = || format!("the number {text} is too large");
    let value = if whole {
        text.parse().map(Ast::Int).map_err(|_| bad())?
    } else {
        let value = text.parse().or_else(|_| Decimal::from_scientific(text));
        Ast::Num(value.map_err(|_| bad())?)
    };
    Ok((value, rest))
}

/// Operators from loosest to tightest. `Not` sits between `And` and the comparisons, and a
/// minus sign between `*` and `^`.
const NOT: usize = 3;
const NEGATE: usize = 9;

fn operator(token: &Token) -> Option<(usize, Op)> {
    Some(match token {
        Token::Word(word, true) => match word.to_ascii_lowercase().as_str() {
            "xor" => (0, Op::Xor),
            "or" | "orelse" => (1, Op::Or),
            "and" | "andalso" => (2, Op::And),
            "is" => (4, Op::Is),
            "isnot" => (4, Op::IsNot),
            "like" => (4, Op::Like),
            "mod" => (7, Op::Mod),
            _ => return None,
        },
        Token::Symbol(symbol) => match *symbol {
            "=" => (4, Op::Equal),
            "<>" => (4, Op::NotEqual),
            "<" => (4, Op::Less),
            "<=" => (4, Op::LessEqual),
            ">" => (4, Op::Greater),
            ">=" => (4, Op::GreaterEqual),
            "&" => (5, Op::Join),
            "+" => (6, Op::Plus),
            "-" => (6, Op::Minus),
            "\\" => (8, Op::WholeDivide),
            "*" => (9, Op::Times),
            "/" => (9, Op::Divide),
            "^" => (11, Op::Power),
            _ => return None,
        },
        _ => return None,
    })
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
}

impl Parser {
    fn take(&mut self, symbol: &str) -> bool {
        let found = self.tokens.get(self.at) == Some(&Token::Symbol(leak(symbol)));
        self.at += usize::from(found);
        found
    }

    fn expect(&mut self, symbol: &str) -> Result<(), String> {
        if self.take(symbol) { Ok(()) } else { Err(format!("a \"{symbol}\" is missing")) }
    }

    fn binary(&mut self, loosest: usize) -> Result<Ast, String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err("the expression is nested too deeply".into());
        }
        let mut left = self.unary(loosest)?;
        while let Some((level, op)) = self.tokens.get(self.at).and_then(operator) {
            if level < loosest {
                break;
            }
            self.at += 1;
            let right = self.binary(level + 1)?;
            left = Ast::Binary(op, left.into(), right.into());
        }
        self.depth -= 1;
        Ok(left)
    }

    fn unary(&mut self, loosest: usize) -> Result<Ast, String> {
        if let Some(Token::Word(word, true)) = self.tokens.get(self.at)
            && word.eq_ignore_ascii_case("not")
        {
            self.at += 1;
            return Ok(Ast::Not(self.binary(loosest.max(NOT))?.into()));
        }
        if self.take("-") {
            return Ok(match self.binary(loosest.max(NEGATE + 1))? {
                Ast::Int(n) => Ast::Int(-n),
                Ast::Num(n) => Ast::Num(-n),
                other => Ast::Negate(other.into()),
            });
        }
        if self.take("+") {
            return self.binary(loosest.max(NEGATE + 1));
        }
        self.postfix()
    }

    fn postfix(&mut self) -> Result<Ast, String> {
        let mut ast = match self.tokens.get(self.at).cloned() {
            Some(Token::Value(value)) => {
                self.at += 1;
                value
            }
            Some(Token::Word(word, plain)) => {
                self.at += 1;
                match word.to_ascii_lowercase().as_str() {
                    "true" if plain => Ast::Bool(true),
                    "false" if plain => Ast::Bool(false),
                    "nothing" if plain => Ast::Nothing,
                    _ => Ast::Name(word),
                }
            }
            Some(Token::Symbol("(")) => {
                self.at += 1;
                let inner = self.binary(0)?;
                self.expect(")")?;
                inner
            }
            _ => return Err("a value is missing".into()),
        };
        loop {
            if self.take(".") {
                ast = Ast::Member(ast.into(), self.name()?);
            } else if self.take("!") {
                let Ast::Name(collection) = ast else {
                    return Err("\"!\" was not expected".into());
                };
                ast = Ast::Item(collection, self.name()?);
            } else if self.take("(") {
                let mut arguments = Vec::new();
                if !self.take(")") {
                    loop {
                        arguments.push(self.binary(0)?);
                        if !self.take(",") {
                            break;
                        }
                    }
                    self.expect(")")?;
                }
                ast = Ast::Call(ast.into(), arguments);
            } else {
                return Ok(ast);
            }
        }
    }

    fn name(&mut self) -> Result<String, String> {
        let Some(Token::Word(word, _)) = self.tokens.get(self.at) else {
            return Err("a name is missing".into());
        };
        self.at += 1;
        Ok(word.clone())
    }
}

/// The entry of [`SYMBOLS`] with this text.
fn leak(symbol: &str) -> &'static str {
    SYMBOLS.iter().find(|s| **s == symbol).copied().unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Brackets everywhere, to show what belongs to what.
    fn shape(source: &str) -> String {
        fn show(ast: &Ast) -> String {
            match ast {
                Ast::Int(n) => n.to_string(),
                Ast::Num(n) => n.to_string(),
                Ast::Text(t) => format!("'{t}'"),
                Ast::Date(t) => format!("#{t}#"),
                Ast::Bool(b) => b.to_string(),
                Ast::Nothing => "nothing".into(),
                Ast::Name(n) => n.clone(),
                Ast::Item(a, b) => format!("{a}!{b}"),
                Ast::Member(a, b) => format!("{}.{b}", show(a)),
                Ast::Call(a, b) => {
                    format!("{}({})", show(a), b.iter().map(show).collect::<Vec<_>>().join(","))
                }
                Ast::Negate(a) => format!("-[{}]", show(a)),
                Ast::Not(a) => format!("not[{}]", show(a)),
                Ast::Binary(op, a, b) => format!("[{} {op:?} {}]", show(a), show(b)),
            }
        }
        parse(source).map_or_else(|e| format!("error: {e}"), |a| show(&a))
    }

    #[test]
    fn precedence() {
        for (source, expected) in [
            ("1 + 2 * 3", "[1 Plus [2 Times 3]]"),
            ("1 - 2 - 3", "[[1 Minus 2] Minus 3]"),
            ("-2 ^ 2", "-[[2 Power 2]]"),
            ("-a * b", "[-[a] Times b]"),
            ("2 ^ -1", "[2 Power -1]"),
            ("a & b + c", "[a Join [b Plus c]]"),
            ("7 Mod 4 * 2", "[7 Mod [4 Times 2]]"),
            ("8 \\ 2 * 2", "[8 WholeDivide [2 Times 2]]"),
            ("Not a = b And c", "[not[[a Equal b]] And c]"),
            ("a OrElse b AndAlso c", "[a Or [b And c]]"),
            ("a = Not b", "[a Equal not[b]]"),
            ("a Is Nothing Or b", "[[a Is nothing] Or b]"),
        ] {
            assert_eq!(shape(source), expected, "{source}");
        }
    }

    #[test]
    fn values_and_calls() {
        for (source, expected) in [
            ("Fields!Net_Price.Value", "Fields!Net_Price.Value"),
            ("Parameters!Ids.Value(0)", "Parameters!Ids.Value(0)"),
            ("Fields!A.Value.ToString(\"N2\")", "Fields!A.Value.ToString('N2')"),
            ("\"say \"\"hi\"\"\"", "'say \"hi\"'"),
            ("\"x\"c", "'x'"),
            ("1.50D + .5 + 2L + 1E3", "[[[1.50 Plus 0.5] Plus 2] Plus 1000]"),
            ("#1/31/2026#", "#1/31/2026#"),
            ("IIf(a, _\r\n b, \"\") ' a remark", "IIf(a,b,'')"),
            ("true AND [And]", "[true And And]"),
            ("Today()", "Today()"),
            ("(a", "error: a \")\" is missing"),
            ("a b", "error: the expression could not be read"),
            ("1 +", "error: a value is missing"),
            ("\"a", "error: a text has no closing quote"),
        ] {
            assert_eq!(shape(source), expected, "{source}");
        }
        assert!(shape(&"(".repeat(5000)).contains("too deeply"));
        assert!(shape(&"-".repeat(5000)).contains("too deeply"));
        assert!(shape(&"Not ".repeat(5000)).contains("too deeply"));
    }
}
