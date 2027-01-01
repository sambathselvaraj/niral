//! Turns Visual Basic expressions into the ones Niral runs.
//!
//! The rule here: give the same result, or refuse. In particular Visual Basic takes an empty
//! value for 0 or "", which Niral does not, so that is written out where it matters.

use crate::names::{format_string, quote};
use crate::vb::{Ast, Op};
use rust_decimal::Decimal;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Int,
    Num,
    Text,
    Date,
    Bool,
    List,
    /// `Nothing`
    Empty,
    /// The file does not say.
    Unknown,
}

impl Kind {
    fn is_number(self) -> bool {
        matches!(self, Kind::Int | Kind::Num)
    }

    fn or(self, other: Kind) -> Kind {
        match (self, other) {
            (a, b) if a == b => a,
            (Kind::Empty, k) | (k, Kind::Empty) => k,
            (a, b) if a.is_number() && b.is_number() => Kind::Num,
            _ => Kind::Unknown,
        }
    }
}

#[derive(Debug)]
pub struct Field {
    pub name: String,
    pub from: FieldSource,
    pub kind: Kind,
}

#[derive(Debug)]
pub enum FieldSource {
    Column(String),
    Calculated(Ast),
    /// Why it could not be read.
    Broken(String),
}

#[derive(Debug, Default)]
pub struct Dataset {
    pub name: String,
    pub fields: Vec<Field>,
}

#[derive(Debug)]
pub struct Parameter {
    pub name: String,
    pub kind: Kind,
    pub multi: bool,
    pub labels: Labels,
}

#[derive(Debug)]
pub enum Labels {
    None,
    List(Vec<(Ast, String)>),
    Dataset { dataset: String, value: String, label: String },
}

/// What expressions can refer to.
#[derive(Debug, Default)]
pub struct Names {
    pub datasets: Vec<Dataset>,
    pub parameters: Vec<Parameter>,
}

/// Where in the report an expression stands.
#[derive(Clone, Debug, Default)]
pub struct Place {
    pub table: Option<Table>,
    /// Outermost first.
    pub groups: Vec<Group>,
    /// Where the table stands, if that is inside another one.
    pub outer: Option<Box<Place>>,
}

impl Place {
    /// The table on the page that this is in.
    fn outermost(&self) -> Option<&Table> {
        self.outer.as_ref().and_then(|o| o.outermost()).or(self.table.as_ref())
    }

    fn has_group(&self, name: &str) -> bool {
        self.groups.iter().any(|g| g.name == name)
            || self.outer.as_ref().is_some_and(|o| o.has_group(name))
    }
}

#[derive(Clone, Debug)]
pub struct Table {
    pub name: String,
    pub dataset: String,
    pub filtered: bool,
    /// Has columns that come from the data.
    pub matrix: bool,
}

#[derive(Clone, Debug)]
pub struct Group {
    pub name: String,
    /// One instance per row.
    pub detail: bool,
}

/// How tightly the outermost part of a piece of code binds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    If,
    Or,
    And,
    Compare,
    Plus,
    Times,
    Power,
    Unary,
    Atom,
}

#[derive(Clone, Debug)]
pub struct Code {
    pub text: String,
    pub kind: Kind,
    maybe_empty: bool,
    level: Level,
}

impl Code {
    fn new(text: impl Into<String>, kind: Kind, level: Level) -> Self {
        Code { text: text.into(), kind, maybe_empty: false, level }
    }

    fn atom(text: impl Into<String>, kind: Kind) -> Self {
        Self::new(text, kind, Level::Atom)
    }

    fn empty(mut self, maybe_empty: bool) -> Self {
        self.maybe_empty = maybe_empty;
        self
    }

    fn at(&self, level: Level) -> String {
        if self.level < level { format!("({})", self.text) } else { self.text.clone() }
    }

    /// What Visual Basic would read instead of an empty value.
    fn instead(self, default: &str) -> Self {
        if !self.maybe_empty {
            return self;
        }
        Code::atom(format!("({} ?? {default})", self.at(Level::Atom)), self.kind)
    }
}

type Result<T = Code> = std::result::Result<T, String>;

pub struct Converter<'a> {
    pub names: &'a Names,
    pub place: &'a Place,
    /// The dataset that `Fields` refers to.
    dataset: Option<&'a str>,
    in_summary: bool,
    /// Calculated fields being written out, to notice one that needs itself.
    open: Vec<String>,
    /// Fields used in a way that depends on their type, which the file does not give.
    pub guessed: Vec<String>,
}

impl<'a> Converter<'a> {
    pub fn new(names: &'a Names, place: &'a Place) -> Self {
        let only = match &names.datasets[..] {
            [only] => Some(only.name.as_str()),
            _ => None,
        };
        let dataset = place.table.as_ref().map(|t| t.dataset.as_str()).or(only);
        Converter {
            names,
            place,
            dataset,
            in_summary: false,
            open: Vec::new(),
            guessed: Vec::new(),
        }
    }

    /// For the filter and the calculated fields of a dataset.
    pub fn for_dataset(names: &'a Names, place: &'a Place, dataset: &'a str) -> Self {
        let mut converter = Self::new(names, place);
        converter.dataset = Some(dataset);
        // There is nothing to summarize over while the rows are being read.
        converter.in_summary = true;
        converter
    }

    pub fn convert(&mut self, ast: &Ast) -> Result {
        Ok(match ast {
            Ast::Int(n) => {
                Code::new(n.to_string(), Kind::Int, if *n < 0 { Level::Unary } else { Level::Atom })
            }
            Ast::Num(n) => {
                let mut text = n.to_string();
                if !text.contains('.') {
                    text.push_str(".0");
                }
                let level = if n.is_sign_negative() { Level::Unary } else { Level::Atom };
                Code::new(text, Kind::Num, level)
            }
            Ast::Text(t) => Code::atom(quote(t), Kind::Text),
            Ast::Date(t) => date_literal(t, true)?,
            Ast::Bool(b) => Code::atom(b.to_string(), Kind::Bool),
            Ast::Nothing => Code::atom("()", Kind::Empty).empty(true),
            Ast::Name(name) => self.function(&name.to_ascii_lowercase(), name, &[])?,
            Ast::Item(collection, name) => self.item(collection, name, "")?,
            Ast::Member(target, member) => match &**target {
                Ast::Item(collection, name) => self.item(collection, name, member)?,
                Ast::Name(n) if n.eq_ignore_ascii_case("globals") => {
                    self.item("globals", member, "")?
                }
                _ => match path(ast) {
                    Some(path) => self.function_or_method(&path, ast, &[])?,
                    None => self.method(target, member, &[])?,
                },
            },
            Ast::Call(target, arguments) => self.call(target, arguments)?,
            Ast::Negate(a) => {
                let a = self.number(a)?;
                Code::new(format!("-{}", a.at(Level::Unary)), a.kind, Level::Unary)
            }
            Ast::Not(a) => {
                let a = self.truth(a)?;
                Code::new(format!("!{}", a.at(Level::Unary)), Kind::Bool, Level::Unary)
            }
            Ast::Binary(op, a, b) => self.operator(*op, a, b)?,
        })
    }

    // Values wanted as one kind.

    pub fn number(&mut self, ast: &Ast) -> Result {
        let a = self.convert(ast)?;
        self.as_number(a)
    }

    fn as_number(&mut self, a: Code) -> Result {
        Ok(match a.kind {
            Kind::Int | Kind::Num => a.instead("0"),
            Kind::Unknown => {
                self.guess(&a);
                Code { kind: Kind::Num, ..a }.instead("0")
            }
            Kind::Empty => Code::atom("0", Kind::Int),
            Kind::Text => Code::atom(format!("number({})", a.text), Kind::Num)
                .empty(a.maybe_empty)
                .instead("0"),
            Kind::Bool => return Err("it calculates with a yes/no value".into()),
            Kind::Date => return Err("it calculates with a date".into()),
            Kind::List => return Err("it calculates with a list".into()),
        })
    }

    fn whole(&mut self, ast: &Ast) -> Result {
        let a = self.number(ast)?;
        Ok(match a.kind {
            Kind::Int => a,
            _ => Code::atom(format!("round_even({}, 0).to_int()", a.text), Kind::Int),
        })
    }

    fn text(&mut self, ast: &Ast) -> Result {
        let a = self.convert(ast)?;
        Ok(match a.kind {
            Kind::Text => a.instead("\"\""),
            Kind::Empty => Code::atom("\"\"", Kind::Text),
            Kind::Unknown => {
                self.guess(&a);
                Code { kind: Kind::Text, ..a }.instead("\"\"")
            }
            Kind::List => return Err("it uses a list as a text".into()),
            Kind::Date => Code::atom(format!("format({}, \"\")", a.text), Kind::Text),
            Kind::Bool => Code::atom(yes_no(&a.instead("false")), Kind::Text),
            Kind::Int | Kind::Num => {
                let a = a.instead("\"\"");
                Code::atom(format!("text({})", a.text), Kind::Text)
            }
        })
    }

    fn date(&mut self, ast: &Ast) -> Result {
        let a = self.convert(ast)?;
        match a.kind {
            Kind::Date | Kind::Empty => Ok(a),
            Kind::Unknown => {
                self.guess(&a);
                Ok(Code { kind: Kind::Date, ..a })
            }
            Kind::Text => match ast {
                Ast::Text(t) => date_literal(t, false),
                _ => Ok(Code::atom(format!("datetime({})", a.text), Kind::Date)),
            },
            _ => Err("it uses something else as a date".into()),
        }
    }

    pub fn truth(&mut self, ast: &Ast) -> Result {
        let a = self.convert(ast)?;
        Ok(match a.kind {
            Kind::Bool => a.instead("false"),
            Kind::Int | Kind::Num => Code::new(
                format!("{} != 0", a.instead("0").at(Level::Plus)),
                Kind::Bool,
                Level::Compare,
            ),
            Kind::Unknown => {
                self.guess(&a);
                Code { kind: Kind::Bool, ..a }.instead("false")
            }
            Kind::Empty => Code::atom("false", Kind::Bool),
            _ => return Err("it uses something else as a yes/no value".into()),
        })
    }

    pub fn like(&mut self, text: &Ast, pattern: &Ast) -> Result {
        let (text, pattern) = (self.text(text)?.text, self.text(pattern)?.text);
        Ok(Code::atom(format!("like({text}, {pattern})"), Kind::Bool))
    }

    fn guess(&mut self, a: &Code) {
        // Only what comes straight from the data; anything else was reported already.
        if let Some(name) = a.text.strip_prefix("fields[\"").and_then(|t| t.strip_suffix("\"]"))
            && !self.guessed.iter().any(|g| g == name)
        {
            self.guessed.push(name.into());
        }
    }

    // Fields, parameters and globals.

    fn item(&mut self, collection: &str, name: &str, member: &str) -> Result {
        let member = member.to_ascii_lowercase();
        match collection.to_ascii_lowercase().as_str() {
            "fields" => match member.as_str() {
                "" | "value" => self.field(name),
                "ismissing" => Ok(Code::atom("false", Kind::Bool)),
                _ => Err(format!("Niral knows only the value of a field, not its {member}")),
            },
            "parameters" => self.parameter(name, &member),
            "globals" => Ok(match name.to_ascii_lowercase().as_str() {
                "pagenumber" | "overallpagenumber" => Code::atom("globals.page", Kind::Int),
                "totalpages" | "overalltotalpages" => Code::atom("globals.total_pages", Kind::Int),
                "executiontime" => Code::atom("globals.run_at", Kind::Date),
                "reportname" => Code::atom("globals.report_name", Kind::Text),
                _ => return Err(format!("Niral has no counterpart for Globals!{name}")),
            }),
            "user" if name.eq_ignore_ascii_case("userid") => {
                Ok(Code::atom("globals.username", Kind::Text))
            }
            _ => Err(format!("Niral has no counterpart for {collection}!{name}")),
        }
    }

    fn field(&mut self, name: &str) -> Result {
        let dataset = self
            .dataset
            .ok_or("it uses a field outside a table, and the report has several datasets")?;
        let field = self
            .names
            .datasets
            .iter()
            .find(|d| d.name == dataset)
            .and_then(|d| d.fields.iter().find(|f| f.name.eq_ignore_ascii_case(name)))
            .ok_or_else(|| format!("dataset {dataset} has no field {name}"))?;
        match &field.from {
            FieldSource::Column(column) => {
                Ok(Code::atom(format!("fields[{}]", quote(column)), field.kind).empty(true))
            }
            FieldSource::Broken(reason) => Err(format!("the calculated field {name}: {reason}")),
            FieldSource::Calculated(ast) => {
                if self.open.contains(&field.name) {
                    return Err(format!("the calculated field {name} needs itself"));
                }
                if self.open.len() > 8 {
                    return Err("calculated fields are nested too deeply".into());
                }
                self.open.push(field.name.clone());
                let code = self.convert(ast);
                self.open.pop();
                code.map_err(|e| format!("the calculated field {name}: {e}"))
            }
        }
    }

    fn parameter(&mut self, name: &str, member: &str) -> Result {
        let p = self
            .names
            .parameters
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("there is no parameter {name}"))?;
        let value = format!("params[{}]", quote(&p.name));
        match (member, &p.labels) {
            ("" | "value", _) if p.multi => Ok(Code::atom(value, Kind::List)),
            ("" | "value", _) => Ok(Code::atom(value, p.kind).empty(true)),
            ("count", _) if p.multi => Ok(Code::atom(format!("{value}.len()"), Kind::Int)),
            ("count", _) => Ok(Code::atom("1", Kind::Int)),
            ("ismultivalue", _) => Ok(Code::atom(p.multi.to_string(), Kind::Bool)),
            ("label", _) if p.multi => {
                Err(format!("Niral cannot show the names of several chosen values of {name}"))
            }
            ("label", Labels::List(items)) => {
                let mut text = format!("switch {value} {{ ");
                for (value, label) in items {
                    text += &format!("{} => {}, ", self.convert(value)?.text, quote(label));
                }
                Ok(Code::new(text + "_ => () }", Kind::Text, Level::If).empty(true))
            }
            ("label", Labels::Dataset { dataset, value: from, label }) => Ok(Code::atom(
                format!("lookup({value}, {}, {}, {})", quote(dataset), quote(from), quote(label)),
                Kind::Unknown,
            )
            .empty(true)),
            ("label", Labels::None) => Ok(Code::atom(value, p.kind).empty(true)),
            _ => Err(format!("Niral has no counterpart for Parameters!{name}.{member}")),
        }
    }

    // Operators.

    fn operator(&mut self, op: Op, a: &Ast, b: &Ast) -> Result {
        let symbol = match op {
            Op::Power => return self.arithmetic("**", a, b, Level::Power),
            Op::Times => return self.arithmetic("*", a, b, Level::Times),
            Op::Divide => return self.arithmetic("/", a, b, Level::Times),
            Op::Mod => return self.arithmetic("%", a, b, Level::Times),
            Op::Minus => return self.arithmetic("-", a, b, Level::Plus),
            Op::Plus => {
                let kinds = (self.convert(a)?.kind, self.convert(b)?.kind);
                return match kinds {
                    (Kind::Text, k) | (k, Kind::Text) if !k.is_number() => self.join(&[a, b]),
                    (Kind::Text, _) | (_, Kind::Text) => {
                        Err("it adds a text to a number; SSRS and Niral read that differently"
                            .into())
                    }
                    _ => self.arithmetic("+", a, b, Level::Plus),
                };
            }
            Op::WholeDivide => {
                let (a, b) = (self.whole(a)?, self.whole(b)?);
                return Ok(Code::atom(format!("int_div({}, {})", a.text, b.text), Kind::Int));
            }
            Op::Join => {
                let mut parts = vec![b];
                let mut first = a;
                while let Ast::Binary(Op::Join, left, right) = first {
                    parts.push(right);
                    first = left;
                }
                parts.push(first);
                parts.reverse();
                return self.join(&parts);
            }
            Op::And | Op::Or | Op::Xor => {
                let (kind_a, kind_b) = (self.convert(a)?.kind, self.convert(b)?.kind);
                if kind_a.is_number() && kind_b.is_number() {
                    return Err("it combines numbers bit by bit".into());
                }
                let (a, b) = (self.truth(a)?, self.truth(b)?);
                let (symbol, level) = match op {
                    Op::And => ("&&", Level::And),
                    Op::Or => ("||", Level::Or),
                    _ => ("!=", Level::Compare),
                };
                let inner = if op == Op::Xor { Level::Plus } else { level };
                let text = format!("{} {symbol} {}", a.at(inner), b.at(inner));
                return Ok(Code::new(text, Kind::Bool, level));
            }
            Op::Is | Op::IsNot => {
                let other = match (a, b) {
                    (x, Ast::Nothing) | (Ast::Nothing, x) => x,
                    _ => return Err("Is works only with Nothing".into()),
                };
                return self.is_nothing(other, op == Op::Is);
            }
            Op::Like => return self.like(a, b),
            Op::Equal => "==",
            Op::NotEqual => "!=",
            Op::Less => "<",
            Op::LessEqual => "<=",
            Op::Greater => ">",
            Op::GreaterEqual => ">=",
        };
        self.compare(symbol, a, b)
    }

    fn arithmetic(&mut self, symbol: &str, a: &Ast, b: &Ast, level: Level) -> Result {
        let (a, b) = (self.number(a)?, self.number(b)?);
        let kind = if symbol != "/" && a.kind == Kind::Int && b.kind == Kind::Int {
            Kind::Int
        } else {
            Kind::Num
        };
        // `a - (b - c)`, but `a - b - c` for the other way round.
        let right = match level {
            Level::Plus => Level::Times,
            Level::Times => Level::Power,
            _ => Level::Atom,
        };
        let left = if level == Level::Power { Level::Atom } else { level };
        Ok(Code::new(format!("{} {symbol} {}", a.at(left), b.at(right)), kind, level))
    }

    fn is_nothing(&mut self, a: &Ast, wanted: bool) -> Result {
        let a = self.convert(a)?;
        let symbol = if wanted { "==" } else { "!=" };
        Ok(Code::new(format!("{} {symbol} ()", a.at(Level::Plus)), Kind::Bool, Level::Compare))
    }

    fn compare(&mut self, symbol: &str, ast_a: &Ast, ast_b: &Ast) -> Result {
        let (a, b) = (self.convert(ast_a)?, self.convert(ast_b)?);
        let mut kind = a.kind.or(b.kind);
        if kind == Kind::Unknown {
            // One side can tell what the other is.
            kind = match (a.kind, b.kind) {
                (Kind::Unknown, k) | (k, Kind::Unknown) => k,
                (Kind::Text, k) | (k, Kind::Text) if k.is_number() => Kind::Num,
                (Kind::Text, Kind::Date) | (Kind::Date, Kind::Text) => Kind::Date,
                (Kind::Bool, k) | (k, Kind::Bool) if k.is_number() => {
                    // Visual Basic counts True as -1, so `= 1` is never true there.
                    return Err("it compares a yes/no value with a number".into());
                }
                _ => return Err("it compares two different kinds of value".into()),
            };
        }
        let (a, b) = match kind {
            Kind::Int | Kind::Num => {
                let side = |c: &mut Self, ast: &Ast| match ast {
                    Ast::Text(t) => match t.trim().parse::<Decimal>() {
                        Ok(n) => c.convert(&Ast::Num(n)),
                        Err(_) => Err("it compares a number with a text".into()),
                    },
                    _ => c.number(ast),
                };
                (side(self, ast_a)?, side(self, ast_b)?)
            }
            Kind::Text => (self.text(ast_a)?, self.text(ast_b)?),
            Kind::Bool => {
                // `x = True` is just x.
                let (x, wanted) = match (ast_a, ast_b, symbol) {
                    (x, Ast::Bool(v), "==") | (Ast::Bool(v), x, "==") => (x, *v),
                    (x, Ast::Bool(v), "!=") | (Ast::Bool(v), x, "!=") => (x, !*v),
                    (_, _, "==" | "!=") => {
                        let (a, b) = (self.truth(ast_a)?, self.truth(ast_b)?);
                        let text = format!("{} {symbol} {}", a.at(Level::Plus), b.at(Level::Plus));
                        return Ok(Code::new(text, Kind::Bool, Level::Compare));
                    }
                    _ => return Err("it asks which of two yes/no values is larger".into()),
                };
                return if wanted {
                    self.truth(x)
                } else {
                    self.convert(&Ast::Not(x.clone().into()))
                };
            }
            Kind::Date => {
                let earliest = "date(1, 1, 1)";
                let a = self.date(ast_a)?;
                let b = self.date(ast_b)?;
                (a.instead(earliest), b.instead(earliest))
            }
            Kind::Unknown | Kind::Empty => {
                self.guess(&a);
                self.guess(&b);
                (a, b)
            }
            Kind::List => return Err("it compares a list".into()),
        };
        let text = format!("{} {symbol} {}", a.at(Level::Plus), b.at(Level::Plus));
        Ok(Code::new(text, Kind::Bool, Level::Compare))
    }

    /// Texts and other values one after the other.
    pub fn join(&mut self, parts: &[&Ast]) -> Result {
        let mut out: Vec<String> = Vec::new();
        for part in parts {
            let a = self.convert(part)?;
            let is_text = a.kind == Kind::Text && !a.maybe_empty;
            let formatted = matches!(a.kind, Kind::Date | Kind::Bool);
            let text = match a.kind {
                Kind::Empty => continue,
                Kind::Date => format!("format({}, \"\")", a.text),
                Kind::Bool => yes_no(&a.instead("false")),
                Kind::List => return Err("it uses a list as a text".into()),
                Kind::Text => a.at(Level::Plus),
                Kind::Int | Kind::Num => a.at(Level::Times),
                Kind::Unknown => {
                    self.guess(&a);
                    a.at(Level::Times)
                }
            };
            // Two numbers would be added up.
            if out.is_empty() && !is_text && !formatted && parts.len() > 1 {
                out.push("\"\"".into());
            }
            out.push(text);
        }
        Ok(match &out[..] {
            [] => Code::atom("\"\"", Kind::Text),
            [one] => Code::new(one.clone(), Kind::Text, Level::Plus).empty(parts.len() == 1),
            _ => Code::new(out.join(" + "), Kind::Text, Level::Plus),
        })
    }

    // Calls.

    fn call(&mut self, target: &Ast, arguments: &[Ast]) -> Result {
        if let Some(path) = path(target) {
            // Fields("Name").Value
            if let ("fields" | "parameters" | "globals", [Ast::Text(name)]) =
                (path.to_ascii_lowercase().as_str(), arguments)
            {
                return self.item(&path, name, "");
            }
            return self.function_or_method(&path, target, arguments);
        }
        let list = |c: &mut Self, target: &Ast| {
            c.convert(target).ok().filter(|t| t.kind == Kind::List).map(|t| t.at(Level::Atom))
        };
        match target {
            Ast::Member(inner, method)
                if !matches!(&**inner, Ast::Item(..)) || list(self, target).is_none() =>
            {
                if let (true, Some(items), [index]) =
                    (method.eq_ignore_ascii_case("getvalue"), list(self, inner), arguments)
                {
                    let index = self.whole(index)?;
                    return Ok(Code::atom(format!("{items}[{}]", index.text), Kind::Unknown));
                }
                self.method(inner, method, arguments)
            }
            _ => match (list(self, target), arguments) {
                (Some(items), [index]) => {
                    let kind = self.item_kind(target);
                    let index = self.whole(index)?;
                    Ok(Code::atom(format!("{items}[{}]", index.text), kind))
                }
                _ => Err("it calls something Niral does not know".into()),
            },
        }
    }

    /// `Math.Round` is a function, but `Today.AddDays` a method of what `Today` gives.
    fn function_or_method(&mut self, path: &str, target: &Ast, arguments: &[Ast]) -> Result {
        let found = self.function(&path.to_ascii_lowercase(), path, arguments);
        if let (Err(_), Ast::Member(inner, method)) = (&found, target)
            && self.convert(inner).is_ok()
        {
            return self.method(inner, method, arguments);
        }
        found
    }

    /// What a list of parameter values or texts holds.
    fn item_kind(&self, list: &Ast) -> Kind {
        match list {
            Ast::Member(item, _) => match &**item {
                Ast::Item(_, name) => self
                    .names
                    .parameters
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(name))
                    .map_or(Kind::Unknown, |p| p.kind),
                _ => Kind::Text,
            },
            _ => Kind::Text,
        }
    }

    /// `value.Method(...)`
    fn method(&mut self, target: &Ast, method: &str, arguments: &[Ast]) -> Result {
        let name = method.to_ascii_lowercase();
        let with = |arguments: &[Ast]| {
            let mut all = vec![target.clone()];
            all.extend_from_slice(arguments);
            all
        };
        let minutes = |factor: i64, n: &Ast| {
            Ast::Binary(Op::Times, n.clone().into(), Ast::Int(factor).into())
        };
        match (name.as_str(), arguments) {
            ("value", []) => self.convert(target),
            ("tostring", []) => self.function("cstr", method, &with(&[])),
            ("tostring", [_]) => self.function("format", method, &with(arguments)),
            ("toshortdatestring", []) => {
                self.function("format", method, &with(&[Ast::Text("d".into())]))
            }
            ("tolongdatestring", []) => {
                self.function("format", method, &with(&[Ast::Text("D".into())]))
            }
            ("year" | "month" | "day" | "hour" | "minute" | "second", []) => {
                self.function(&name, method, &with(&[]))
            }
            ("date", []) => {
                let a = self.date(target)?;
                Ok(Code::atom(format!("date_of({})", a.text), Kind::Date).empty(a.maybe_empty))
            }
            ("adddays", [n]) => self.shift(target, "add_days", n),
            ("addmonths", [n]) => self.shift(target, "add_months", n),
            ("addyears", [n]) => self.shift(target, "add_months", &minutes(12, n)),
            ("addhours", [n]) => self.shift(target, "add_minutes", &minutes(60, n)),
            ("addminutes", [n]) => self.shift(target, "add_minutes", n),
            ("toupper" | "tolower" | "trim", []) => self.function(&name, method, &with(&[])),
            ("length", []) if self.convert(target)?.kind == Kind::List => Ok(Code::atom(
                format!("{}.len()", self.convert(target)?.at(Level::Atom)),
                Kind::Int,
            )),
            ("length", []) => self.function("len", method, &with(&[])),
            ("substring", [start, ..]) if arguments.len() <= 2 => {
                let text = self.text(target)?.at(Level::Atom);
                let mut inside = self.whole(start)?.text;
                if let Some(length) = arguments.get(1) {
                    inside += &format!(", {}", self.whole(length)?.text);
                }
                Ok(Code::atom(format!("{text}.sub_string({inside})"), Kind::Text))
            }
            ("contains" | "startswith" | "endswith", [other]) => {
                let (text, other) = (self.text(target)?.at(Level::Atom), self.text(other)?.text);
                let name = match name.as_str() {
                    "contains" => "contains",
                    "startswith" => "starts_with",
                    _ => "ends_with",
                };
                Ok(Code::atom(format!("{text}.{name}({other})"), Kind::Bool))
            }
            ("replace", [_, _]) => self.function("replace", method, &with(arguments)),
            ("split", [_]) => self.function("split", method, &with(arguments)),
            _ => Err(format!("Niral has no counterpart for .{method}")),
        }
    }

    fn shift(&mut self, date: &Ast, function: &str, n: &Ast) -> Result {
        let (date, n) = (self.date(date)?, self.whole(n)?);
        Ok(Code::atom(format!("{function}({}, {})", date.text, n.text), Kind::Date)
            .empty(date.maybe_empty))
    }

    /// `path` is in lower case, `name` as written.
    fn function(&mut self, path: &str, name: &str, args: &[Ast]) -> Result {
        let mut path = path;
        for prefix in ["system.", "microsoft.visualbasic."] {
            path = path.strip_prefix(prefix).unwrap_or(path);
        }
        for module in ["strings.", "dateandtime.", "interaction.", "information.", "conversion."] {
            path = path.strip_prefix(module).unwrap_or(path);
        }
        let missing = || Err(format!("Niral has no counterpart for {name}"));
        let count = args.len();
        Ok(match (path, args) {
            ("iif" | "if", [condition, yes, no]) => {
                let condition = self.truth(condition)?.text;
                let (yes, no) = (self.convert(yes)?, self.convert(no)?);
                let text = format!("if {condition} {{ {} }} else {{ {} }}", yes.text, no.text);
                Code::new(text, yes.kind.or(no.kind), Level::If)
                    .empty(yes.maybe_empty || no.maybe_empty)
            }
            ("if", [value, other]) => {
                let (a, b) = (self.convert(value)?, self.convert(other)?);
                let text = format!("({} ?? {})", a.at(Level::Atom), b.at(Level::Atom));
                Code::atom(text, a.kind.or(b.kind)).empty(b.maybe_empty)
            }
            ("switch", _) if count >= 2 && count.is_multiple_of(2) => {
                let mut text = String::new();
                let (mut kind, mut empty, mut closed) = (Kind::Empty, false, false);
                for (i, pair) in args.as_chunks::<2>().0.iter().enumerate() {
                    let value = self.convert(&pair[1])?;
                    kind = kind.or(value.kind);
                    empty |= value.maybe_empty;
                    if pair[0] == Ast::Bool(true) && i > 0 {
                        text += &format!("{{ {} }}", value.text);
                        closed = true;
                        break;
                    }
                    let condition = self.truth(&pair[0])?.text;
                    text += &format!("if {condition} {{ {} }} else ", value.text);
                }
                if !closed {
                    text += "{ () }";
                }
                Code::new(text, kind, Level::If).empty(empty || !closed)
            }
            ("choose", [index, choices @ ..]) if !choices.is_empty() => {
                let mut text = format!("switch {} {{ ", self.whole(index)?.at(Level::Atom));
                let mut kind = Kind::Empty;
                for (i, choice) in choices.iter().enumerate() {
                    let choice = self.convert(choice)?;
                    kind = kind.or(choice.kind);
                    text += &format!("{} => {}, ", i + 1, choice.at(Level::Atom));
                }
                Code::new(text + "_ => () }", kind, Level::If).empty(true)
            }
            ("isnothing" | "isdbnull", [a]) => self.is_nothing(a, true)?,
            ("string.isnullorempty", [a]) => {
                Code::new(format!("{} == \"\"", self.text(a)?.text), Kind::Bool, Level::Compare)
            }

            (
                "sum" | "avg" | "min" | "max" | "first" | "last" | "count" | "countdistinct",
                [value, scope @ ..],
            ) if count <= 2 => self.summary(path, value, scope.first())?,
            ("countrows", _) if count <= 1 => match self.scope(args.first())? {
                Some(scope) => Code::atom(format!("count({})", quote(&scope)), Kind::Int),
                None => Code::atom("count()", Kind::Int),
            },
            ("runningvalue", [value, Ast::Name(how), scope]) => {
                let scope = self.outer_scope(scope)?;
                let (value, kind) = match how.to_ascii_lowercase().as_str() {
                    "sum" => {
                        let value = self.inside(value)?;
                        (value.text, value.kind)
                    }
                    "count" => {
                        let value = self.inside(value)?.at(Level::Plus);
                        (format!("if {value} == () {{ 0 }} else {{ 1 }}"), Kind::Int)
                    }
                    _ => return Err(format!("Niral has no running {how}")),
                };
                Code::atom(format!("running_sum({value}, {})", quote(&scope)), kind).empty(true)
            }
            ("rownumber", [scope]) => {
                let scope = quote(&self.outer_scope(scope)?);
                if self.place.groups.last().is_some_and(|g| g.detail) {
                    Code::atom(format!("row_number({scope})"), Kind::Int)
                } else {
                    // Up to the last row of the group, as in SSRS.
                    Code::atom(format!("running_sum(1, {scope})"), Kind::Int)
                }
            }
            ("lookup", [source, key, result, Ast::Text(dataset)]) => {
                let source = self.convert(source)?.text;
                let outer = self.dataset;
                let found = self.names.datasets.iter().find(|d| &d.name == dataset);
                let found = found.ok_or_else(|| format!("there is no dataset {dataset}"))?;
                self.dataset = Some(&found.name);
                let columns = (self.convert(key), self.convert(result));
                self.dataset = outer;
                let column = |c: &Code| {
                    let name = c.text.strip_prefix("fields[").and_then(|t| t.strip_suffix(']'));
                    let name = name.filter(|n| !n.contains(']')).map(str::to_owned);
                    name.ok_or("Niral can look up only by a plain field")
                };
                let (key, result) = (columns.0?, columns.1?);
                let text = format!(
                    "lookup({source}, {}, {}, {})",
                    quote(dataset),
                    column(&key)?,
                    column(&result)?
                );
                Code::atom(text, result.kind).empty(true)
            }

            ("format", [value, Ast::Text(format)])
            | ("string.format", [Ast::Text(format), value])
                if path == "format" || format.starts_with("{0:") && format.ends_with('}') =>
            {
                let value = self.convert(value)?;
                if matches!(value.kind, Kind::Text | Kind::Bool | Kind::List) {
                    return Err("it formats something that is not a number or date".into());
                }
                let format =
                    format.strip_prefix("{0:").map_or(format.as_str(), |f| &f[..f.len() - 1]);
                let format = format_string(format, value.kind)?;
                Code::atom(format!("format({}, {})", value.text, quote(&format)), Kind::Text)
            }
            ("formatnumber" | "formatcurrency" | "formatpercent", [value, ..]) if count <= 2 => {
                let letter = match path {
                    "formatnumber" => 'N',
                    "formatcurrency" => 'C',
                    _ => 'P',
                };
                let places = match args.get(1) {
                    None => 2,
                    Some(Ast::Int(n @ 0..=28)) => *n,
                    _ => return Err("the number of decimals is not a plain number".into()),
                };
                let value = self.number(value)?.text;
                Code::atom(format!("format({value}, \"{letter}{places}\")"), Kind::Text)
            }
            ("formatdatetime", [value, ..]) if count <= 2 => {
                let style =
                    args.get(1).map_or(Some("dateformat.generaldate".into()), |a| match a {
                        Ast::Int(n) => Some(n.to_string()),
                        a => self::path(a).map(|p| p.to_ascii_lowercase()),
                    });
                let format = match style.as_deref() {
                    Some("dateformat.generaldate" | "0" | "vbgeneraldate") => "",
                    Some("dateformat.longdate" | "1" | "vblongdate") => "D",
                    Some("dateformat.shortdate" | "2" | "vbshortdate") => "d",
                    Some("dateformat.longtime" | "3" | "vblongtime") => "h:mm:ss tt",
                    Some("dateformat.shorttime" | "4" | "vbshorttime") => "HH:mm",
                    _ => return missing(),
                };
                let value = self.date(value)?.text;
                Code::atom(format!("format({value}, \"{format}\")"), Kind::Text)
            }

            ("cstr" | "convert.tostring", [a]) => self.text(a)?,
            ("cint" | "clng" | "cshort" | "convert.toint32" | "convert.toint64", [a]) => {
                self.whole(a)?
            }
            ("cdbl" | "cdec" | "csng" | "val" | "convert.todecimal" | "convert.todouble", [a]) => {
                self.number(a)?
            }
            ("cbool" | "convert.toboolean", [a]) => self.truth(a)?,
            ("cdate" | "convert.todatetime" | "datetime.parse" | "datevalue", [a]) => {
                self.date(a)?
            }

            ("abs" | "math.abs", [a]) => self.on_number(a, "abs")?,
            ("int" | "floor" | "math.floor", [a]) => self.on_number(a, "floor")?,
            ("ceiling" | "math.ceiling", [a]) => self.on_number(a, "ceiling")?,
            ("fix" | "math.truncate", [a]) => {
                Code { kind: Kind::Int, ..self.on_number(a, "to_int")? }
            }
            ("sqrt" | "math.sqrt", [a]) => Code::atom(
                format!("sqrt({}.to_decimal())", self.number(a)?.at(Level::Atom)),
                Kind::Num,
            ),
            ("math.max" | "math.min", [a, b]) => {
                let name = &path[5..];
                let (a, b) = (self.number(a)?, self.number(b)?);
                Code::atom(format!("{name}({}, {})", a.text, b.text), a.kind.or(b.kind))
            }
            ("round" | "math.round", [value, rest @ ..]) if count <= 3 => {
                let (places, mode) = match rest {
                    [] => (0, None),
                    [Ast::Int(n)] => (*n, None),
                    [Ast::Int(n), mode] => (*n, Some(mode)),
                    [mode] => (0, Some(mode)),
                    _ => return Err("the number of decimals is not a plain number".into()),
                };
                let function = match mode.and_then(self::path).map(|p| p.to_ascii_lowercase()) {
                    None if mode.is_none() => "round_even",
                    Some(p) if p.ends_with("midpointrounding.toeven") => "round_even",
                    Some(p) if p.ends_with("midpointrounding.awayfromzero") => "round",
                    _ => return Err("the number of decimals is not a plain number".into()),
                };
                let value = self.number(value)?;
                Code::atom(format!("{function}({}, {places})", value.text), value.kind)
            }

            ("ucase" | "toupper", [a]) => self.on_text(a, "to_upper()")?,
            ("lcase" | "tolower", [a]) => self.on_text(a, "to_lower()")?,
            ("trim", [a]) => Code::atom(format!("trimmed({})", self.text(a)?.text), Kind::Text),
            ("len", [a]) => Code { kind: Kind::Int, ..self.on_text(a, "len()")? },
            ("left", [a, n]) => {
                let n = self.whole(n)?.text;
                self.on_text(a, &format!("sub_string(0, {n})"))?
            }
            ("right", [a, Ast::Int(n @ 1..)]) => self.on_text(a, &format!("sub_string(-{n})"))?,
            ("mid", [a, start, rest @ ..]) if count <= 3 => {
                let start = match start {
                    Ast::Int(n @ 1..) => (n - 1).to_string(),
                    start => format!("{} - 1", self.whole(start)?.at(Level::Plus)),
                };
                let length = match rest.first() {
                    Some(n) => format!(", {}", self.whole(n)?.text),
                    None => String::new(),
                };
                self.on_text(a, &format!("sub_string({start}{length})"))?
            }
            ("replace", [a, from, to]) => {
                let parts = [self.text(a)?.text, self.text(from)?.text, self.text(to)?.text];
                Code::atom(format!("replaced({})", parts.join(", ")), Kind::Text)
            }
            ("instr", [a, b]) => {
                let (a, b) = (self.text(a)?.at(Level::Atom), self.text(b)?.text);
                Code::new(format!("{a}.index_of({b}) + 1"), Kind::Int, Level::Plus)
            }
            ("split", [a, separator]) => {
                let separator = self.text(separator)?.text;
                Code { kind: Kind::List, ..self.on_text(a, &format!("split({separator})"))? }
            }
            ("join", [list, separator @ ..]) if count <= 2 => {
                let list = self.convert(list)?;
                if list.kind != Kind::List {
                    return Err("Join needs a parameter with several values".into());
                }
                let separator = match separator.first() {
                    Some(s) => self.text(s)?.text,
                    None => "\" \"".into(),
                };
                Code::atom(format!("join({}, {separator})", list.text), Kind::Text)
            }
            ("chr" | "chrw", [Ast::Int(n @ 1..=0xffff)]) => {
                let c = char::from_u32(*n as u32).ok_or("that character does not exist")?;
                Code::atom(quote(&c.to_string()), Kind::Text)
            }
            ("vbcrlf" | "vblf" | "vbcr" | "vbnewline" | "environment.newline", []) => {
                Code::atom("\"\\n\"", Kind::Text)
            }
            ("vbtab", []) => Code::atom("\"\\t\"", Kind::Text),

            ("today" | "datetime.today" | "date.today", []) => Code::atom("today()", Kind::Date),
            ("now" | "datetime.now" | "date.now", []) => Code::atom("now()", Kind::Date),
            ("year" | "month" | "day" | "hour" | "minute" | "second", [d]) => {
                let d = self.date(d)?;
                Code::atom(format!("{}.{path}", d.at(Level::Atom)), Kind::Int).empty(d.maybe_empty)
            }
            ("weekday", [d, first @ ..]) if count <= 2 => {
                let first = first.first().map(|f| match f {
                    Ast::Int(n) => n.to_string(),
                    f => self::path(f).unwrap_or_default().to_ascii_lowercase(),
                });
                let d = self.date(d)?.at(Level::Atom);
                match first.as_deref() {
                    None | Some("1" | "firstdayofweek.sunday" | "vbsunday") => {
                        Code::new(format!("{d}.weekday % 7 + 1"), Kind::Int, Level::Plus)
                    }
                    Some("2" | "firstdayofweek.monday" | "vbmonday") => {
                        Code::atom(format!("{d}.weekday"), Kind::Int)
                    }
                    _ => return missing(),
                }
            }
            ("monthname", [month, ..]) if count <= 2 => {
                let month = self.whole(month)?.text;
                let format = match args.get(1) {
                    None | Some(Ast::Bool(false)) => "MMMM",
                    Some(Ast::Bool(true)) => "MMM",
                    _ => return missing(),
                };
                Code::atom(format!("format(date(2000, {month}, 1), \"{format}\")"), Kind::Text)
            }
            ("weekdayname", [day, ..]) if count <= 2 => {
                let format = match args.get(1) {
                    None | Some(Ast::Bool(false)) => "dddd",
                    Some(Ast::Bool(true)) => "ddd",
                    _ => return missing(),
                };
                // January 2, 2000 was a Sunday.
                let day = self.whole(day)?.text;
                let text = format!("format(add_days(date(2000, 1, 1), {day}), \"{format}\")");
                Code::atom(text, Kind::Text)
            }
            ("dateserial", [year, month, day]) => {
                let year = self.whole(year)?.text;
                if let (Ast::Int(m @ 1..=12), Ast::Int(d @ 1..=28)) = (month, day) {
                    return Ok(Code::atom(format!("date({year}, {m}, {d})"), Kind::Date));
                }
                // Month 13 and day 0 are allowed, and often used.
                let less = |c: &mut Self, ast: &Ast| {
                    Ok::<_, String>(match ast {
                        Ast::Int(n) => (n - 1).to_string(),
                        _ => format!("{} - 1", c.whole(ast)?.at(Level::Plus)),
                    })
                };
                let (month, day) = (less(self, month)?, less(self, day)?);
                Code::atom(
                    format!("add_days(add_months(date({year}, 1, 1), {month}), {day})"),
                    Kind::Date,
                )
            }
            ("dateadd", [interval, n, date]) => {
                let times =
                    |factor| Ast::Binary(Op::Times, n.clone().into(), Ast::Int(factor).into());
                match unit(interval).as_deref() {
                    Some("d") => self.shift(date, "add_days", n)?,
                    Some("ww") => self.shift(date, "add_days", &times(7))?,
                    Some("m") => self.shift(date, "add_months", n)?,
                    Some("q") => self.shift(date, "add_months", &times(3))?,
                    Some("yyyy") => self.shift(date, "add_months", &times(12))?,
                    Some("h") => self.shift(date, "add_minutes", &times(60))?,
                    Some("n") => self.shift(date, "add_minutes", n)?,
                    _ => return missing(),
                }
            }
            ("datediff", [interval, from, to]) => {
                let (from, to) = (self.date(from)?, self.date(to)?);
                let empty = from.maybe_empty || to.maybe_empty;
                let (a, b) = (from.at(Level::Atom), to.at(Level::Atom));
                match unit(interval).as_deref() {
                    Some("d") => {
                        Code::atom(format!("days_between({}, {})", from.text, to.text), Kind::Int)
                    }
                    Some("m") => Code::new(
                        format!("({b}.year - {a}.year) * 12 + {b}.month - {a}.month"),
                        Kind::Int,
                        Level::Plus,
                    ),
                    Some("yyyy") => {
                        Code::new(format!("{b}.year - {a}.year"), Kind::Int, Level::Plus)
                    }
                    _ => return missing(),
                }
                .empty(empty)
            }
            ("datepart", [interval, date]) => {
                let part = match unit(interval).as_deref() {
                    Some("yyyy") => "year",
                    Some("q") => "quarter",
                    Some("m") => "month",
                    Some("d") => "day",
                    Some("h") => "hour",
                    Some("n") => "minute",
                    _ => return missing(),
                };
                let d = self.date(date)?;
                Code::atom(format!("{}.{part}", d.at(Level::Atom)), Kind::Int).empty(d.maybe_empty)
            }
            _ if path.starts_with("code.") => {
                return Err(format!(
                    "it calls the report's own code, {name}; write that function \
                                    as a report script"
                ));
            }
            _ => return missing(),
        })
    }

    fn on_number(&mut self, a: &Ast, method: &str) -> Result {
        let a = self.number(a)?;
        Ok(Code::atom(format!("{}.{method}()", a.at(Level::Atom)), a.kind))
    }

    fn on_text(&mut self, a: &Ast, method: &str) -> Result {
        Ok(Code::atom(format!("{}.{method}", self.text(a)?.at(Level::Atom)), Kind::Text))
    }

    // Summaries.

    /// The value inside a summary, which is worked out for every row.
    fn inside(&mut self, value: &Ast) -> Result {
        if self.in_summary {
            return Err("it has a summary where there is nothing to summarize".into());
        }
        self.in_summary = true;
        let result = self.convert(value);
        self.in_summary = false;
        result
    }

    fn summary(&mut self, path: &str, value: &Ast, scope: Option<&Ast>) -> Result {
        let scope = self.scope(scope)?;
        let outer = self.dataset;
        if let Some(d) = self.names.datasets.iter().find(|d| Some(&d.name) == scope.as_ref()) {
            self.dataset = Some(&d.name);
        }
        let value = self.inside(value);
        self.dataset = outer;
        let value = value?;
        let (name, kind) = match path {
            "countdistinct" => ("count_distinct", Kind::Int),
            "count" => ("count", Kind::Int),
            "avg" => ("avg", Kind::Num),
            other => (other, value.kind),
        };
        if matches!(name, "sum" | "avg") {
            match value.kind {
                Kind::Text => return Err("it adds up texts".into()),
                Kind::Bool => return Err("it adds up yes/no values".into()),
                _ => {}
            }
        }
        let scope = scope.map_or(String::new(), |s| format!(", {}", quote(&s)));
        Ok(Code::atom(format!("{name}({}{scope})", value.text), kind)
            .empty(!name.starts_with("count")))
    }

    /// The scope to write, or nothing where both programs would pick the same one.
    fn scope(&mut self, scope: Option<&Ast>) -> Result<Option<String>> {
        if self.in_summary {
            return Err("it has a summary where there is nothing to summarize".into());
        }
        let table = self.place.table.as_ref();
        let name = match scope {
            None | Some(Ast::Nothing) => {
                return match (table, self.place.groups.last()) {
                    // A summary in a detail row covers that row alone.
                    (Some(t), Some(g)) if g.detail && t.matrix => {
                        Err("it summarizes a single record of a matrix".into())
                    }
                    (Some(_), Some(g)) if g.detail => Ok(Some(g.name.clone())),
                    (Some(_), _) => Ok(None),
                    (None, _) => match self.dataset {
                        Some(only) => Ok(Some(only.into())),
                        None => Err("it does not say which dataset to summarize".into()),
                    },
                };
            }
            Some(Ast::Text(name)) => name,
            Some(_) => return Err("the scope of a summary is not a plain name".into()),
        };
        if self.place.has_group(name) {
            return Ok(Some(name.clone()));
        }
        // Inside another table, only what surrounds both has a name.
        if let (Some(t), Some(_)) = (table, &self.place.outer)
            && &t.name == name
        {
            return match &self.place.groups[..] {
                [] => Ok(None),
                _ => Err(format!("{name} is inside another table, where it has no name in Niral")),
            };
        }
        if let Some(t) = self.place.outermost() {
            // In Niral the dataset's name means the rows this table shows.
            if &t.name == name {
                return Ok(Some(t.dataset.clone()));
            }
            if &t.dataset == name && t.filtered {
                return Err(format!(
                    "it summarizes all of {name}, but inside this filtered table Niral would \
                     count only the rows shown"
                ));
            }
        }
        if self.names.datasets.iter().any(|d| &d.name == name) {
            return Ok(Some(name.clone()));
        }
        Err(format!("there is no group or dataset {name} around it"))
    }

    /// The scope of a running value, where `Nothing` means the whole table.
    fn outer_scope(&mut self, scope: &Ast) -> Result<String> {
        match (&self.place.table, scope) {
            (None, _) => Err("a running value works only inside a table".into()),
            (Some(_), Ast::Nothing) if self.place.outer.is_some() => {
                Err("a running value in a table inside another one needs the name of a group"
                    .into())
            }
            (Some(t), Ast::Nothing) => Ok(t.dataset.clone()),
            (Some(_), scope) => {
                Ok(self.scope(Some(scope))?.ok_or("a running value needs the name of a group")?)
            }
        }
    }
}

fn yes_no(a: &Code) -> String {
    format!("(if {} {{ \"True\" }} else {{ \"False\" }})", a.text)
}

/// `System.Math.Round`, if the expression is nothing but names.
fn path(ast: &Ast) -> Option<String> {
    match ast {
        Ast::Name(name) => Some(name.clone()),
        Ast::Member(inner, name) => Some(format!("{}.{name}", path(inner)?)),
        _ => None,
    }
}

/// The unit of `DateAdd` and its relatives, as Visual Basic's short code.
fn unit(ast: &Ast) -> Option<String> {
    let text = match ast {
        Ast::Text(t) => t.to_ascii_lowercase(),
        other => path(other)?.to_ascii_lowercase().rsplit('.').next()?.to_owned(),
    };
    Some(match text.as_str() {
        "day" | "dayofyear" | "y" => "d".into(),
        "month" => "m".into(),
        "year" => "yyyy".into(),
        "quarter" => "q".into(),
        "weekofyear" => "ww".into(),
        "hour" => "h".into(),
        "minute" => "n".into(),
        _ => text,
    })
}

/// `1/31/2026` is always month first between `#` signs. In a text it depends on the
/// server's language, so there only `2026-01-31` will do.
fn date_literal(text: &str, month_first: bool) -> Result {
    let numbers = |separator| -> Option<Vec<i64>> {
        text.split(separator).map(|p| p.trim().parse().ok()).collect()
    };
    let (y, m, d) = match (numbers('/').as_deref(), numbers('-').as_deref()) {
        (Some([m, d, y]), _) if month_first && *y > 31 => (*y, *m, *d),
        (_, Some([y, m, d])) if *y > 31 => (*y, *m, *d),
        _ => return Err(format!("the date \"{text}\" could not be read")),
    };
    Ok(Code::atom(format!("date({y}, {m}, {d})"), Kind::Date))
}

/// Replaces the texts an expression can result in, such as "Bold" or "LightGrey".
pub fn map_results(ast: &Ast, map: &dyn Fn(&str) -> Option<Ast>) -> Result<Ast> {
    let each = |asts: &[Ast], from: usize, step: usize| -> Result<Vec<Ast>> {
        asts.iter()
            .enumerate()
            .map(|(i, a)| {
                if i >= from && (i - from).is_multiple_of(step) {
                    map_results(a, map)
                } else {
                    Ok(a.clone())
                }
            })
            .collect()
    };
    Ok(match ast {
        Ast::Text(t) => map(t).ok_or_else(|| format!("\"{t}\" is not known"))?,
        Ast::Call(target, args) => match path(target).map(|p| p.to_ascii_lowercase()).as_deref() {
            Some("iif" | "if" | "choose") => Ast::Call(target.clone(), each(args, 1, 1)?),
            Some("switch") => Ast::Call(target.clone(), each(args, 1, 2)?),
            _ => ast.clone(),
        },
        _ => ast.clone(),
    })
}
