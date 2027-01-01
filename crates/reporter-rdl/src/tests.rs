//! Converted expressions, run by the real engine.

use crate::convert::{
    Converter, Dataset, Field, FieldSource, Group, Kind, Labels, Names, Parameter, Place, Table,
};
use crate::vb;
use reporter_engine::model::{self, Cell, ItemKind, Member, TablixRow, TextBox};
use reporter_engine::text::Fonts;
use reporter_engine::value::{Column, DataTable, Value};
use reporter_engine::{Input, ParamValue};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

fn names() -> Names {
    let column = |name: &str, column: &str, kind| Field {
        name: name.into(),
        from: FieldSource::Column(column.into()),
        kind,
    };
    let calculated = |name: &str, vb: &str| Field {
        name: name.into(),
        from: FieldSource::Calculated(vb::parse(vb).unwrap()),
        kind: Kind::Unknown,
    };
    Names {
        datasets: vec![
            Dataset {
                name: "Sales".into(),
                fields: vec![
                    column("Region", "region", Kind::Text),
                    column("Unit_Price", "Unit Price", Kind::Num),
                    column("Qty", "qty", Kind::Int),
                    column("Sold", "sold", Kind::Date),
                    column("Paid", "paid", Kind::Bool),
                    column("Any", "any", Kind::Unknown),
                    calculated("Amount", "Fields!Qty.Value * Fields!Unit_Price.Value"),
                    calculated("Loop", "Fields!Loop.Value + 1"),
                ],
            },
            Dataset {
                name: "Other".into(),
                fields: vec![column("Id", "id", Kind::Int), column("Name", "name", Kind::Text)],
            },
        ],
        parameters: vec![
            Parameter { name: "Year".into(), kind: Kind::Int, multi: false, labels: Labels::None },
            Parameter {
                name: "Region".into(),
                kind: Kind::Text,
                multi: false,
                labels: Labels::List(vec![(vb::Ast::Text("N".into()), "North".into())]),
            },
            Parameter { name: "Ids".into(), kind: Kind::Int, multi: true, labels: Labels::None },
            Parameter {
                name: "Who".into(),
                kind: Kind::Int,
                multi: false,
                labels: Labels::Dataset {
                    dataset: "Other".into(),
                    value: "id".into(),
                    label: "name".into(),
                },
            },
        ],
    }
}

fn place(detail: bool) -> Place {
    Place {
        table: Some(Table {
            name: "Tablix1".into(),
            dataset: "Sales".into(),
            filtered: false,
            matrix: false,
        }),
        groups: [("Regions", false), ("Details", true)]
            .into_iter()
            .take(if detail { 2 } else { 1 })
            .map(|(name, detail)| Group { name: name.into(), detail })
            .collect(),
        outer: None,
    }
}

fn convert(source: &str, detail: bool) -> Result<String, String> {
    let (names, place) = (names(), place(detail));
    let ast = vb::parse(source)?;
    Converter::new(&names, &place).convert(&ast).map(|c| c.text)
}

/// The results in the header row of each region, or in each record.
fn run(sources: &[&str], detail: bool) -> Vec<Vec<String>> {
    let column =
        |(name, data_type): (&str, model::DataType)| Column { name: name.into(), data_type };
    use model::DataType::*;
    let columns = [
        ("region", Text),
        ("Unit Price", Decimal),
        ("qty", Integer),
        ("sold", Date),
        ("paid", Boolean),
        ("any", Integer),
    ];
    let day = |m, d| Value::Date(chrono::NaiveDate::from_ymd_opt(2026, m, d).unwrap());
    let row = |r: &str, price: Option<&str>, qty: Option<i64>, sold, paid| {
        vec![
            Value::Text(r.into()),
            price.map_or(Value::Null, |p| Value::Decimal(p.parse().unwrap())),
            qty.map_or(Value::Null, Value::Int),
            sold,
            paid,
            Value::Null,
        ]
    };
    let sales = vec![
        row("N", Some("2.50"), Some(2), day(1, 31), Value::Bool(true)),
        row("N", None, Some(3), day(3, 1), Value::Bool(false)),
        row("N", Some("1.00"), None, Value::Null, Value::Null),
        row("S", Some("4.00"), Some(5), day(12, 15), Value::Bool(true)),
    ];
    let other = vec![vec![Value::Int(7), Value::Text("Asha".into())]];
    let data = HashMap::from([
        (
            "Sales".to_string(),
            DataTable::new(columns.map(column).into_iter().collect(), sales).unwrap(),
        ),
        (
            "Other".to_string(),
            DataTable::new([("id", Integer), ("name", Text)].map(column).into(), other).unwrap(),
        ),
    ]);
    let cells = sources
        .iter()
        .map(|s| {
            let code = convert(s, detail).unwrap_or_else(|e| panic!("{s}: {e}"));
            let text = TextBox { text: format!("={code}"), ..Default::default() };
            Cell { col_span: 1, content: Some(ItemKind::Text(text)) }
        })
        .collect::<Vec<_>>();
    let group = |name: &str, by: &[&str], children| Member {
        group: Some(model::Group {
            name: name.into(),
            by: by.iter().map(|b| b.to_string()).collect(),
            sort: Vec::new(),
            filter: None,
            top: None,
        }),
        children,
        ..Default::default()
    };
    let inside = if detail { group("Details", &[], vec![]) } else { Member::default() };
    let dataset = |name: &str| model::Dataset {
        name: name.into(),
        source: None,
        column_types: Vec::new(),
        transform: None,
    };
    let report = model::Report {
        schema_version: 1,
        name: "Test".into(),
        page: Default::default(),
        locale: Default::default(),
        parameters: Vec::new(),
        datasets: vec![dataset("Sales"), dataset("Other")],
        script: String::new(),
        design: None,
        page_header: Default::default(),
        page_footer: Default::default(),
        trusted: Default::default(),
        body: model::Section {
            height: Default::default(),
            items: vec![model::Item {
                name: "Tablix1".into(),
                x: Default::default(),
                y: Default::default(),
                width: reporter_engine::units::Um(1000),
                height: reporter_engine::units::Um(1000),
                visible: true.into(),
                new_page: false,
                kind: ItemKind::Tablix(Box::new(model::Tablix {
                    dataset: "Sales".into(),
                    top: None,
                    filter: None,
                    columns: vec![reporter_engine::units::Um(20_000); cells.len()],
                    rows: vec![TablixRow { height: reporter_engine::units::Um(5000), cells }],
                    row_groups: vec![group("Regions", &["fields.region"], vec![inside])],
                    column_groups: Vec::new(),
                    row_header_widths: Vec::new(),
                    column_header_heights: Vec::new(),
                    corner: Cell::default(),
                    no_rows_text: None,
                })),
            }],
        },
    };
    let params = BTreeMap::from([
        ("Year".to_string(), ParamValue::One(Value::Int(2026))),
        ("Region".to_string(), ParamValue::One(Value::Text("N".into()))),
        ("Ids".to_string(), ParamValue::Many(vec![Value::Int(1), Value::Int(2)])),
        ("Who".to_string(), ParamValue::One(Value::Int(7))),
    ]);
    let input = Input {
        data,
        params,
        assets: HashMap::new(),
        fonts: &Fonts::bundled(),
        user: "someone".into(),
        run_at: "2026-03-05T09:30:00Z".parse().unwrap(),
        control: Arc::default(),
        library: None,
    };
    let out = reporter_engine::export(&report, input, true).unwrap_or_else(|e| panic!("{e:?}"));
    let text = String::from_utf8(out.bytes).unwrap();
    // No value here has a comma or a line break in it.
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(|l| l.split(',').map(str::to_owned).collect())
        .collect()
}

/// Each expression with its result in every record, or in the header of every region.
fn check(cases: &[(&str, &[&str])], detail: bool) {
    let sources: Vec<&str> = cases.iter().map(|c| c.0).collect();
    let rows = run(&sources, detail);
    for (i, (source, expected)) in cases.iter().enumerate() {
        let found: Vec<&str> = rows.iter().map(|r| r[i].as_str()).collect();
        assert_eq!(&found[..], *expected, "{source} became {}", convert(source, detail).unwrap());
    }
}

#[test]
fn empty_values_count_as_zero() {
    check(
        &[
            ("Fields!Qty.Value * Fields!Unit_Price.Value", &["5.00", "0", "0", "20.00"]),
            ("Fields!Amount.Value + 1", &["6.00", "1", "1", "21.00"]),
            ("Fields!Qty.Value", &["2", "3", "", "5"]),
            ("IIf(Fields!Qty.Value < 1, \"none\", \"some\")", &["some", "some", "none", "some"]),
            ("IIf(Fields!Qty.Value = 0, \"zero\", \"x\")", &["x", "x", "zero", "x"]),
            ("IIf(IsNothing(Fields!Qty.Value), \"empty\", \"x\")", &["x", "x", "empty", "x"]),
            ("IIf(Fields!Qty.Value Is Nothing, 1, 0)", &["0", "0", "1", "0"]),
            ("IIf(Fields!Sold.Value < Today(), \"late\", \"\")", &["late", "late", "late", ""]),
            ("IIf(Fields!Paid.Value, \"paid\", \"open\")", &["paid", "open", "open", "paid"]),
            ("IIf(Not Fields!Paid.Value And Fields!Qty.Value > 1, 1, 2)", &["2", "1", "2", "2"]),
            ("-Fields!Qty.Value + 1", &["-1", "-2", "1", "-4"]),
        ],
        true,
    );
}

#[test]
fn summaries() {
    // In a record, SSRS summarizes that record alone.
    check(
        &[
            ("Sum(Fields!Qty.Value)", &["2", "3", "", "5"]),
            ("Sum(Fields!Qty.Value, \"Regions\")", &["5", "5", "5", "5"]),
            ("Sum(Fields!Qty.Value, \"Tablix1\")", &["10", "10", "10", "10"]),
            ("Fields!Qty.Value / Sum(Fields!Qty.Value, \"Sales\")", &["0.2", "0.3", "0", "0.5"]),
            ("CountRows()", &["1", "1", "1", "1"]),
            ("RowNumber(Nothing)", &["1", "2", "3", "4"]),
            ("RowNumber(\"Regions\")", &["1", "2", "3", "1"]),
            ("RunningValue(Fields!Qty.Value, Sum, Nothing)", &["2", "5", "5", "10"]),
            ("RunningValue(Fields!Qty.Value, Count, \"Regions\")", &["1", "2", "2", "1"]),
            ("IIf(RowNumber(Nothing) Mod 2, \"odd\", \"even\")", &["odd", "even", "odd", "even"]),
        ],
        true,
    );
    check(
        &[
            ("Sum(Fields!Qty.Value)", &["5", "5"]),
            ("Sum(Fields!Amount.Value)", &["5.00", "20.00"]),
            ("Sum(Fields!Qty.Value + Fields!Unit_Price.Value)", &["8.50", "9.00"]),
            ("Count(Fields!Qty.Value)", &["2", "1"]),
            ("CountRows()", &["3", "1"]),
            ("CountRows(\"Sales\")", &["4", "4"]),
            ("CountDistinct(Fields!Paid.Value)", &["2", "1"]),
            ("Max(Fields!Unit_Price.Value) - Min(Fields!Unit_Price.Value)", &["1.50", "0.00"]),
            ("Sum(IIf(Fields!Paid.Value, Fields!Qty.Value, 0))", &["2", "5"]),
            ("First(Fields!Name.Value, \"Other\")", &["Asha", "Asha"]),
            ("RowNumber(Nothing)", &["3", "4"]),
            ("Fields!Region.Value & \" (\" & CountRows() & \")\"", &["N (3)", "S (1)"]),
            ("Lookup(7, Fields!Id.Value, Fields!Name.Value, \"Other\")", &["Asha", "Asha"]),
        ],
        false,
    );
}

#[test]
fn texts_and_numbers() {
    check(
        &[
            ("1 & 2", &["12", "12"]),
            ("\"a\" & Nothing & 1.50", &["a1.50", "a1.50"]),
            ("\"n: \" & 1 + 2", &["n: 3", "n: 3"]),
            ("\"Paid: \" & True", &["Paid: True", "Paid: True"]),
            ("(\"abc\" Like \"a*\") & \" \" & (\"x7\" Like \"[!x]#\")", &["True False"; 2]),
            ("7 \\ 2 & \"/\" & 7 Mod 4 & \"/\" & 2 ^ 3", &["3/3/8", "3/3/8"]),
            ("Round(0.5) & Round(1.5) & Round(2.5)", &["022", "022"]),
            ("Math.Round(2.5, 0, MidpointRounding.AwayFromZero)", &["3", "3"]),
            ("CInt(2.5) + CInt(3.5)", &["6", "6"]),
            ("\"is \" & Int(-2.5) & Fix(-2.5) & Math.Ceiling(2.1) & Abs(-4)", &["is -3-234"; 2]),
            ("Math.Floor(5) + CInt(Math.Sqrt(16))", &["9", "9"]),
            (
                "Left(\"abcdef\", 2) & Right(\"abcdef\", 2) & Mid(\"abcdef\", 3, 2)",
                &["abefcd", "abefcd"],
            ),
            ("Trim(\"  x \") & UCase(\"a\") & Len(\"four\")", &["xA4", "xA4"]),
            ("Replace(\"a-b-c\", \"-\", \"+\")", &["a+b+c", "a+b+c"]),
            ("InStr(\"hello\", \"l\") & InStr(\"hello\", \"z\")", &["30", "30"]),
            ("\"abc\".Substring(1, 1) & \"abc\".Contains(\"b\")", &["bTrue", "bTrue"]),
            ("Split(\"a|b\", \"|\")(1) & Split(\"a|b\", \"|\").GetValue(0)", &["ba", "ba"]),
            ("Switch(1 = 2, \"a\", 2 = 2, \"b\", True, \"c\")", &["b", "b"]),
            ("Switch(1 = 2, \"a\")", &["", ""]),
            ("Choose(2, \"a\", \"b\")", &["b", "b"]),
            ("IIf(1 = 1, 5, 6) + 1", &["6", "6"]),
            ("(1 + 2) * (3 - (1 - 2))", &["12", "12"]),
            ("10 - 4 / 2 - 1", &["7", "7"]),
            ("If(Nothing, \"none\")", &["none", "none"]),
            ("CDec(\"1.5\") * 2", &["3.0", "3.0"]),
            ("Format(0.256, \"P1\") & \" \" & FormatNumber(2, 1)", &["25.6% 2.0", "25.6% 2.0"]),
            ("String.Format(\"{0:0.00}\", 1.5)", &["1.50", "1.50"]),
            ("System.Math.Max(1, 2)", &["2", "2"]),
        ],
        false,
    );
}

#[test]
fn dates_and_parameters() {
    check(
        &[
            ("DateSerial(2026, 2 + 1, 0)", &["2026-02-28"; 2]),
            ("DateSerial(Year(Today()), 1, 1)", &["2026-01-01"; 2]),
            ("DateAdd(\"m\", 1, #1/31/2026#)", &["2026-02-28"; 2]),
            ("DateAdd(DateInterval.Day, -1, Today())", &["2026-03-04"; 2]),
            ("Today.AddYears(1).AddDays(1)", &["2027-03-06"; 2]),
            ("Now.Date.Year + Today.Month", &["2029"; 2]),
            ("DateDiff(\"d\", #1/1/2026#, #2/1/2026#)", &["31"; 2]),
            ("DateDiff(DateInterval.Month, #11/30/2025#, #2/1/2026#)", &["3"; 2]),
            ("Weekday(#1/4/2026#) & Weekday(#1/5/2026#)", &["12"; 2]),
            ("WeekdayName(1) & \" \" & MonthName(3, True)", &["Sunday Mar"; 2]),
            ("Format(#1/5/2026#, \"dd.MM.yyyy\")", &["05.01.2026"; 2]),
            ("#1/5/2026#.ToString(\"MMM yyyy\")", &["Jan 2026"; 2]),
            ("Format(DateAdd(\"h\", 5, #1/5/2026#), \"HH:mm\")", &["05:00"; 2]),
            ("Parameters!Year.Value & \" \" & Parameters!Region.Label", &["2026 North"; 2]),
            ("Join(Parameters!Ids.Value, \"/\") & Parameters!Ids.Count", &["1/22"; 2]),
            ("Parameters!Ids.Value(1) * 10", &["20"; 2]),
            ("Parameters!Who.Label", &["Asha"; 2]),
            ("parameters!year.value = \"2026\"", &["true"; 2]),
            ("User!UserID & \" \" & Globals!ReportName", &["someone Test"; 2]),
        ],
        false,
    );
}

/// Better no result than another one.
#[test]
fn refusals() {
    for (source, reason) in [
        ("Fields!Missing.Value", "has no field"),
        ("Fields!Loop.Value", "needs itself"),
        ("Code.Tax(1)", "own code"),
        ("ReportItems!Box.Value", "no counterpart"),
        ("Previous(Fields!Qty.Value)", "no counterpart"),
        ("StDev(Fields!Qty.Value)", "no counterpart"),
        ("LookupSet(1, Fields!Id.Value, Fields!Name.Value, \"Other\")", "no counterpart"),
        ("Sum(Sum(Fields!Qty.Value))", "nothing to summarize"),
        ("Sum(Fields!Qty.Value, \"Elsewhere\")", "no group or dataset"),
        ("Fields!Paid.Value = 1", "yes/no value with a number"),
        ("\"5\" + 1", "adds a text to a number"),
        ("3 And 1", "bit by bit"),
        ("RunningValue(Fields!Qty.Value, Avg, Nothing)", "running"),
        ("CDate(\"1/2/2026\")", "could not be read"),
        ("Fields!Paid.Value = \"x\"", "kinds of value"),
        ("Format(1, \"#,0;(#,0)\")", "format"),
        ("DateDiff(\"ww\", Today(), Now())", "no counterpart"),
    ] {
        let error = convert(source, false).expect_err(source);
        assert!(error.contains(reason), "{source}: {error}");
    }
    let names = names();
    let mut filtered = place(false);
    filtered.table.as_mut().unwrap().filtered = true;
    let all = vb::parse("Sum(Fields!Qty.Value, \"Sales\")").unwrap();
    assert!(
        Converter::new(&names, &filtered).convert(&all).unwrap_err().contains("filtered table")
    );
    let shown = vb::parse("Sum(Fields!Qty.Value, \"Tablix1\")").unwrap();
    assert!(Converter::new(&names, &filtered).convert(&shown).is_ok());
}

#[test]
fn formats_and_colours() {
    use crate::names::{color, format_string, points, size};
    let format = |f: &str, k| format_string(f, k).unwrap_or_else(|_| "refused".into());
    for (from, kind, to) in [
        ("n2", Kind::Num, "N2"),
        ("C", Kind::Unknown, "C"),
        ("d", Kind::Date, "d"),
        ("D", Kind::Unknown, "D"),
        ("D4", Kind::Int, "0000"),
        ("F1", Kind::Num, "F1"),
        ("#,0.00", Kind::Num, "#,0.00"),
        ("'$'#,0.00", Kind::Num, "$#,0.00"),
        ("#,0;-#,0", Kind::Num, "#,0"),
        ("#,0;(#,0)", Kind::Num, "refused"),
        ("0.0%", Kind::Num, "P1"),
        ("#,##0,", Kind::Num, "refused"),
        ("dd-MMM-yy", Kind::Unknown, "dd-MMM-yy"),
        ("MM/dd/yyyy HH:mm", Kind::Date, "MM/dd/yyyy HH:mm"),
        ("X", Kind::Int, "refused"),
        ("E2", Kind::Num, "refused"),
    ] {
        assert_eq!(format(from, kind), to, "{from}");
    }
    assert_eq!(color("LightGrey"), Some(Some("#d3d3d3".into())));
    assert_eq!(color("#80ff0000"), Some(Some("#ff0000".into())));
    assert_eq!(color("Transparent"), Some(None));
    assert_eq!(color("Nonsense"), None);
    assert_eq!(size("1in").unwrap().0, 25_400);
    assert_eq!(size("2.54 cm").unwrap().0, 25_400);
    assert_eq!(size("1é"), None);
    assert_eq!(points("10pt"), Some(10.0));
}
