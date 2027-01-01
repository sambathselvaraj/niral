use super::*;
use crate::model::{DataType, LocaleSettings};
use std::time::{Duration, Instant};

fn dec(text: &str) -> Value {
    Value::Decimal(text.parse().unwrap())
}

fn text(t: &str) -> Value {
    Value::Text(t.into())
}

fn table() -> Arc<DataTable> {
    let columns = [
        ("region", DataType::Text),
        ("qty", DataType::Integer),
        ("price", DataType::Decimal),
        ("count", DataType::Integer),
        ("Unit Price", DataType::Decimal),
        ("due", DataType::Date),
    ]
    .map(|(name, data_type)| Column { name: name.into(), data_type });
    let due = |d| Value::Date(NaiveDate::from_ymd_opt(2026, 1, d).unwrap());
    let rows = vec![
        vec![text("N"), Value::Int(2), dec("1.10"), Value::Int(7), dec("5"), due(1)],
        vec![text("N"), Value::Int(3), dec("0.20"), Value::Int(8), dec("6"), due(20)],
        vec![text("S"), Value::Int(5), Value::Null, Value::Int(9), dec("7"), Value::Null],
    ];
    Arc::new(DataTable::new(columns.into(), rows).unwrap())
}

struct Fixture {
    scripts: Scripts,
    context: Context,
}

impl Fixture {
    fn new(script: &str, control: Control) -> Self {
        let info = RunInfo {
            report_name: "Test".into(),
            user: Person {
                name: "Some One".into(),
                username: "someone".into(),
                groups: vec!["North".into(), "Sales".into()],
            },
            run_at: NaiveDate::from_ymd_opt(2026, 1, 10).unwrap().and_hms_opt(9, 30, 0).unwrap(),
            params: BTreeMap::from([
                ("rate".into(), ParamValue::One(dec("0.5"))),
                ("ids".into(), ParamValue::Many(vec![Value::Int(1), Value::Int(2)])),
            ]),
        };
        let locale = Locale::new(&LocaleSettings::default()).unwrap();
        let data = Arc::new(DataSets::new([("Sales".to_string(), table())]));
        // Inside region N, on its second row.
        let context = Context::new(data, Some("Sales"));
        let north = RowScope::new(Some("Region"), table(), Arc::new([0, 1]), false);
        let detail = RowScope::new(Some("Detail"), table(), Arc::new([1]), true);
        let context = context.within(north).within(detail);
        Fixture {
            scripts: Scripts::new(script, info, locale, Arc::new(control), Room::Usual).unwrap(),
            context,
        }
    }

    fn eval(&mut self, source: &str) -> Result<Value, EvalError> {
        let expr = self.scripts.compile(source, false)?;
        self.scripts.eval(&expr, &self.context)
    }
}

fn check(cases: &[(&str, Value)]) {
    let mut f = Fixture::new("fn net(a, r) { let count = a * r; count }", Control::default());
    for (source, expected) in cases {
        assert_eq!(f.eval(source).as_ref(), Ok(expected), "{source}");
    }
}

fn error(source: &str) -> String {
    Fixture::new("", Control::default()).eval(source).unwrap_err().to_string()
}

#[test]
fn values_and_nulls() {
    check(&[
        ("0.1 + 0.2", dec("0.3")),
        ("1 / 4", dec("0.25")),
        ("7 / 2", dec("3.5")),
        ("int_div(7, 2)", Value::Int(3)),
        ("fields.qty * fields.price", dec("0.60")),
        ("fields[\"Unit Price\"] + 1", dec("7")),
        ("() * 3", Value::Null),
        ("3.5 - ()", Value::Null),
        ("() < 3", Value::Bool(false)),
        ("() > 3", Value::Bool(false)),
        ("() == ()", Value::Bool(true)),
        ("() ?? 5", Value::Int(5)),
        ("\"a\" + ()", text("a")),
        ("\"a\" + 1.50", text("a1.50")),
        ("round(2.5)", dec("3")),
        ("round(1.005, 2)", dec("1.01")),
        ("format(1234.5, \"C2\")", text("$1,234.50")),
        ("params.rate", dec("0.5")),
        ("1 in params.ids", Value::Bool(true)),
        ("globals.report_name", text("Test")),
        ("globals.user + \" is \" + globals.username", text("Some One is someone")),
        ("\"North\" in globals.groups", Value::Bool(true)),
        ("\"South\" in globals.groups", Value::Bool(false)),
        ("join(globals.groups, \", \")", text("North, Sales")),
        ("net(fields.qty, params.rate)", dec("1.5")),
        ("if fields.qty > 2 { \"red\" } else { \"black\" }", text("red")),
    ]);
}

#[test]
fn texts_and_whole_numbers() {
    check(&[
        ("round_even(2.5, 0)", dec("2")),
        ("round_even(3.5, 0)", dec("4")),
        ("round_even(-0.125, 2)", dec("-0.12")),
        ("round_even(7, 0)", Value::Int(7)),
        ("round_even((), 0)", Value::Null),
        ("floor(-1.5)", dec("-2")),
        ("floor(3)", Value::Int(3)),
        ("ceiling(3)", Value::Int(3)),
        ("number(\" 1.50 \")", dec("1.50")),
        ("number(4)", Value::Int(4)),
        ("number(())", Value::Null),
        ("trimmed(\"  a b \")", text("a b")),
        ("trimmed(())", Value::Null),
        ("replaced(\"a-b-c\", \"-\", \"+\")", text("a+b+c")),
        ("replaced(\"abc\", \"\", \"x\")", text("abc")),
        ("replaced((), \"a\", \"b\")", Value::Null),
        ("join([1, 2.50, (), \"x\"], \", \")", text("1, 2.50, , x")),
        ("join([], \", \")", text("")),
        (
            "format(add_minutes(date(\"2026-01-31\"), 1530), \"yyyy-MM-dd HH:mm\")",
            text("2026-02-01 01:30"),
        ),
        ("add_minutes((), 5)", Value::Null),
    ]);
    assert!(error("number(\"abc\")").contains("\"abc\" is not a number"));
    assert!(error("round_even(1.5, 99)").contains("between 0 and 28"));
    assert!(error("add_minutes(now(), 9223372036854775807)").contains("out of range"));
    // Refused before the memory is used.
    let grow =
        "let s = \"aaaaaaaaaa\"; for i in 0..9 { s = replaced(s, \"a\", \"aaaaaaaaaa\"); } s";
    assert!(error(grow).contains("too long"));
}

#[test]
fn dates() {
    let day = |m, d| Value::Date(NaiveDate::from_ymd_opt(2026, m, d).unwrap());
    check(&[
        ("today()", day(1, 10)),
        ("fields.due < today()", Value::Bool(false)),
        ("fields.due > globals.run_at", Value::Bool(true)),
        ("today() < now()", Value::Bool(true)),
        ("today() == date(\"2026-01-10\")", Value::Bool(true)),
        ("add_days(today(), -10)", Value::Date(NaiveDate::from_ymd_opt(2025, 12, 31).unwrap())),
        ("add_months(date(2026, 1, 31), 1)", day(2, 28)),
        ("days_between(today(), fields.due)", Value::Int(10)),
        ("fields.due.year", Value::Int(2026)),
        ("date_of(now())", day(1, 10)),
    ]);
    assert!(error("date(2026, 2, 30)").contains("not a real date"));
}

#[test]
fn aggregates() {
    check(&[
        ("sum(fields.qty)", Value::Int(5)),
        ("sum(fields.qty, \"Sales\")", Value::Int(10)),
        ("sum(fields.qty * fields.price, \"Sales\")", dec("2.80")),
        ("sum(fields.qty, \"Detail\")", Value::Int(3)),
        ("fields.qty / sum(fields.qty)", dec("0.6")),
        ("avg(fields.qty)", dec("2.5")),
        ("avg(fields.price, \"Sales\")", dec("0.65")),
        ("min(fields.price)", dec("0.20")),
        ("max(fields.due, \"Sales\")", Value::Date(NaiveDate::from_ymd_opt(2026, 1, 20).unwrap())),
        ("count()", Value::Int(2)),
        ("count(\"Sales\")", Value::Int(3)),
        ("count(fields.price, \"Sales\")", Value::Int(2)),
        ("count_distinct(fields.region, \"Sales\")", Value::Int(2)),
        ("first(fields.qty)", Value::Int(2)),
        ("last(fields.qty, \"Sales\")", Value::Int(5)),
        ("running_sum(fields.qty)", Value::Int(5)),
        ("running_sum(fields.qty, \"Sales\")", Value::Int(5)),
        ("row_number()", Value::Int(2)),
        ("sum(fields.qty - min(fields.qty))", Value::Int(1)),
        ("lookup(\"S\", \"Sales\", \"region\", \"qty\")", Value::Int(5)),
        ("lookup(\"X\", \"Sales\", \"region\", \"qty\")", Value::Null),
        // Names shared with aggregates stay usable.
        ("fields.count", Value::Int(8)),
        ("let count = 1; count += 1; count", Value::Int(2)),
        ("min(3, 2)", Value::Int(2)),
        ("max(1, 2.5, ())", dec("2.5")),
        ("sum(fields.count) + count()", Value::Int(17)),
    ]);
    // `fields` is restored after an aggregate, even inside the same expression.
    check(&[("sum(fields.qty, \"Sales\") + fields.qty", Value::Int(13))]);
}

#[test]
fn empty_scopes() {
    let mut f = Fixture::new("", Control::default());
    f.context = f.context.within(RowScope::new(None, table(), Arc::new([]), false));
    for (source, expected) in [
        ("sum(fields.qty)", Value::Null),
        ("avg(fields.qty)", Value::Null),
        ("count()", Value::Int(0)),
        ("fields.qty", Value::Null),
    ] {
        assert_eq!(f.eval(source), Ok(expected), "{source}");
    }
}

#[test]
fn errors_point_at_the_original_source() {
    for (source, expected) in [
        ("1 +", "Script is incomplete"),
        ("fields.nope", "there is no field \"nope\""),
        ("params.nope", "there is no parameter \"nope\""),
        ("nope + 1", "nope"),
        ("sum(fields.qty, \"Nope\")", "there is no group or dataset \"Nope\" here"),
        ("sum(fields.region)", "cannot add up a string"),
        ("1 / 0", "division by zero"),
        ("lookup(1, 2, 3, 4)", "lookup() needs a name"),
        ("sum()", "sum() takes a value"),
        ("globals.page", "only in page headers"),
        ("[1]", "a list, not a single value"),
    ] {
        let message = error(source);
        assert!(message.contains(expected), "{source}: {message}");
        assert!(!message.contains("__agg_"), "{message}");
    }
    let mut f = Fixture::new("", Control::default());
    let EvalError::Expr(e) = f.eval("sum(1) + sum(fields.nope)").unwrap_err() else { panic!() };
    assert_eq!((e.line, e.column), (1, 20));
}

#[test]
fn page_numbers_in_headers() {
    let mut f = Fixture::new("", Control::default());
    let expr = f.scripts.compile("`${globals.page} of ${globals.total_pages}`", true).unwrap();
    f.context.page = Some((2, 9));
    assert_eq!(f.scripts.eval(&expr, &f.context), Ok(text("2 of 9")));
}

#[test]
fn sandbox() {
    assert!(error("eval(\"1\")").contains("eval"));
    assert!(error("import \"x\" as y; 1").contains("import"));
    let long = error("let s = \"x\"; loop { s += s; }");
    assert!(long.to_lowercase().contains("length of string too large"), "{long}");
    let big = error("let a = [1]; loop { a += a; }");
    assert!(big.to_lowercase().contains("size of array"), "{big}");

    let deep = Fixture::new("fn f(n) { f(n + 1) }", Control::default()).eval("f(0)");
    assert!(deep.unwrap_err().to_string().to_lowercase().contains("stack overflow"));

    let soon = Control::with_deadline(Instant::now() + Duration::from_millis(50));
    let looped = Fixture::new("", soon).eval("loop { }");
    assert_eq!(looped, Err(EvalError::Stop(Stop::TimedOut)));

    let control = Control::default();
    control.cancel();
    assert_eq!(Fixture::new("", control).eval("loop { }"), Err(EvalError::Stop(Stop::Cancelled)));
}

#[test]
fn transforms() {
    let f = Fixture::new("fn double(n) { n * 2 }", Control::default());
    let out = f
        .scripts
        .transform(
            "rows.filter(|r| r.region == \"N\").map(|r| #{ qty: double(r.qty), extra: \"e\", region: r.region })",
            &table(),
        )
        .unwrap();
    let names: Vec<_> = out.columns().iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["region", "qty", "extra"]);
    assert_eq!(out.rows()[1], [text("N"), Value::Int(6), text("e")]);
    assert_eq!(out.columns()[1].data_type, DataType::Integer);
    let kept = |source: &str| f.scripts.transform(source, &table()).unwrap().rows().len();
    assert_eq!(kept("rows.filter(|r| r.region + \"orth\" in globals.groups)"), 2);
    assert_eq!(kept("rows.filter(|r| r.region == globals.username)"), 0);
    assert_eq!(kept("if \"South\" in globals.groups { rows } else { [] }"), 0);
    assert!(f.scripts.transform("5", &table()).unwrap_err().to_string().contains("list of rows"));
}

#[test]
fn misspelled_functions_are_found_without_running() {
    let mut f =
        Fixture::new("fn net(a) { if a > 0 { today() } else { round(a, 2) } }", Control::default());
    let mut problem = |source: &str| f.scripts.compile(source, false).err().map(|e| e.to_string());
    for (source, column) in [
        ("coun()", 1),
        ("\"a\" + coun()", 7),
        ("sum(coun(fields.qty))", 5),
        ("if fields.qty > 9 { coun() } else { 1 }", 21),
        ("params.ids.map(|i| coun(i))", 20),
    ] {
        let expected = format!("there is no function \"coun\" (line 1, column {column})");
        assert_eq!(problem(source), Some(expected), "{source}");
    }
    for source in [
        "net(fields.qty)",
        "params.ids.filter(|i| i > 1).len()",
        "min(1, 2) + max(1, 2) + int_div(7, 2)",
        "`${count()} of ${format(sum(fields.qty), \"N0\")}`",
        "\"abc\".to_upper().sub_string(0, 1)",
        "type_of(fields.qty) == \"i64\" && -1 < 2 && !false",
        "[1, 2].contains(1) || 1 in [1]",
        "lookup(fields.region, \"Sales\", \"region\", \"qty\")",
        "today().weekday + now().quarter + days_between(today(), add_months(today(), 1))",
    ] {
        assert_eq!(problem(source), None, "{source}");
    }
    assert!(f.scripts.check_transform("rows.map(|r| net(r.qty))").is_ok());
    let method = f.scripts.compile("\"a\".to_uper()", false).unwrap_err();
    assert!(method.message.contains("\"to_uper\""), "{method}");
    assert!(f.scripts.check_transform("rows.filterr(|r| r.qty > 1)").is_err());
    let own = "let tool = #{ twice: |x| x * 2 }; [#{ a: tool.twice(2) }]";
    assert!(f.scripts.check_transform(own).is_ok());
    let transform = f.scripts.check_transform("let x = 1;\nrows.map(|r| nett(r.qty))");
    assert_eq!(transform.unwrap_err().line, 2);
}

/// Each of these needs a copy of all functions. Without a limit that took gigabytes.
#[test]
fn functions_inside_expressions() {
    let script: String = (0..2000).map(|i| format!("fn f{i}() {{ {i} }}\n")).collect();
    let mut f = Fixture::new(&script, Control::default());
    let own = f.scripts.compile("[f7()].map(|x| x + 1)[0]", false).unwrap();
    assert_eq!(f.scripts.eval(&own, &f.context).unwrap(), Value::Int(8));
    let error = (0..100).find_map(|_| f.scripts.compile("[1].map(|x| x)[0]", false).err());
    assert!(error.unwrap().message.contains("in the script of the"));
    let shared = f.scripts.compile("f1999()", false).unwrap();
    assert_eq!(f.scripts.eval(&shared, &f.context).unwrap(), Value::Int(1999));
}

#[test]
fn patterns() {
    let mut fixture = Fixture::new("", Control::default());
    for (t, pattern, expected) in [
        ("", "", true),
        ("", "*", true),
        ("", "?", false),
        ("northeast", "*east", true),
        ("eastern", "*east", false),
        ("eastern", "east*", true),
        ("aXbXc", "a*X*c", true),
        ("aaab", "*ab", true),
        ("abab", "*ab", true),
        ("cat", "c?t", true),
        ("caat", "c?t", false),
        ("A7", "[A-C]#", true),
        ("D7", "[A-C]#", false),
        ("D7", "[!A-C]#", true),
        ("a-c", "a[-]c", true),
        ("a*c", "a[*]c", true),
        ("abc", "a[*]c", false),
        ("a!c", "a[!]c", true),
        ("ac", "a[]c", true),
        ("Abc", "abc", false),
        ("50%", "50%", true),
        ("Zürich", "Z?rich", true),
    ] {
        let found = fixture.eval(&format!("like(\"{t}\", \"{pattern}\")")).unwrap();
        assert_eq!(found, Value::Bool(expected), "{t} like {pattern}");
    }
    check(&[("like((), \"*\")", Value::Bool(false))]);
    assert!(error("like(\"a\", \"[a\")").contains("] is missing"));

    // The worst case takes a moment, not a minute.
    let long = "let t = \"a\"; t.pad(100000, \"a\"); like(t, \"*aaaaaaaaaaaaaaaaaaaaaaaab\")";
    let start = Instant::now();
    assert_eq!(fixture.eval(long).unwrap(), Value::Bool(false));
    assert!(start.elapsed() < Duration::from_secs(2));
    let longer = long.replace("100000", "1000000");
    assert!(error(&longer).contains("too long"));
}
