//! What ends up in Excel and CSV files, read back with another library.

mod common;

use calamine::{Data, Reader, Xlsx, open_workbook_from_rs};
use common::{content, fixture, input, report, rows};
use reporter_engine::model::Report;
use reporter_engine::text::Fonts;
use reporter_engine::{Exported, RenderError};
use serde_json::{Value as Json, json};
use std::io::Cursor;

fn export(report: &Report, data: &Json, as_csv: bool) -> Result<Exported, RenderError> {
    reporter_engine::export(report, input(data, &Fonts::bundled()), as_csv)
}

type Rows = Vec<Vec<Data>>;

fn sheets(report: &Report, data: &Json) -> (Vec<(String, Rows)>, Exported) {
    let exported = export(report, data, false).unwrap();
    let bytes = Cursor::new(exported.bytes.clone());
    let mut book: Xlsx<_> = open_workbook_from_rs(bytes).unwrap();
    let sheets = book.worksheets().into_iter();
    let sheets = sheets.map(|(name, range)| (name, range.rows().map(<[Data]>::to_vec).collect()));
    (sheets.collect(), exported)
}

fn csv(report: &Report, data: &Json) -> String {
    let text = String::from_utf8(export(report, data, true).unwrap().bytes).unwrap();
    text.strip_prefix('\u{feff}').expect("a byte order mark").to_owned()
}

/// A table with one column per text and one row per record.
fn table(texts: &[(&str, Option<&str>)]) -> Json {
    let cell = |(text, format): &(&str, Option<&str>)| json!({"content": {"type": "text", "text": text, "format": format}});
    let cells: Vec<_> = texts.iter().map(cell).collect();
    json!({"type": "tablix", "name": "T", "x": 0, "y": 0, "width": 50000, "height": 10000,
           "dataset": "D", "columns": vec![20000; texts.len()],
           "rows": [{"height": 6000, "cells": cells}], "row_groups": [{"group": {"name": "Row"}}]})
}

fn data(columns: &[(&str, &str)], rows: Json) -> Json {
    let columns: Vec<_> = columns.iter().map(|(n, t)| json!({"name": n, "type": t})).collect();
    json!({"D": {"columns": columns, "rows": rows}})
}

#[test]
fn grouped_tables_keep_values_and_totals() {
    let (report, data) = fixture("grouped");
    let (sheets, exported) = sheets(&report, &data);
    assert_eq!(exported.warnings, []);
    let [(name, rows)] = &sheets[..] else { panic!("{}", sheets.len()) };
    assert_eq!(name, "Sales");
    let bytes = Cursor::new(exported.bytes.clone());
    let mut book: Xlsx<_> = open_workbook_from_rs(bytes).unwrap();
    let merged = book.merge_cells_by_sheet_name("Sales").unwrap();
    assert!(merged.is_empty(), "Excel cannot sort merged cells");
    assert_eq!(rows[0][0], Data::String("Date".into()));
    let records = data["Sales"]["rows"].as_array().unwrap();
    let dated = rows.iter().filter(|r| matches!(r[0], Data::DateTime(_))).count();
    assert_eq!(dated, records.len(), "each record once, with a real date");
    // The grand total in the last row is a number, equal to what the records add up to.
    let total: f64 = records
        .iter()
        .map(|r| r[3].as_f64().unwrap() * r[4].as_str().unwrap().parse::<f64>().unwrap())
        .sum();
    let last = rows.last().unwrap();
    let found = last.iter().any(|c| matches!(c, Data::Float(n) if (n - total).abs() < 0.01));
    assert!(found, "{total} in {last:?}");
    assert_eq!(csv(&report, &data).lines().count(), rows.len());
}

#[test]
fn a_matrix_keeps_its_columns() {
    let (report, data) = fixture("matrix");
    let (sheets, _) = sheets(&report, &data);
    let rows = &sheets[0].1;
    let width = rows[0].len();
    assert!(width > 10 && rows.iter().all(|r| r.len() == width));
    // Below the years and months, every row has its headings and numbers next to them.
    for row in &rows[2..] {
        assert!(matches!(row[0], Data::String(_)), "{row:?}");
        assert!(row[2..].iter().any(|c| matches!(c, Data::Float(_))), "{row:?}");
    }
    let records = data["Sales"]["rows"].as_array().unwrap();
    let sum = |keep: &dyn Fn(&Json) -> bool| -> f64 {
        records.iter().filter(|r| keep(r)).map(|r| r[3].as_f64().unwrap()).sum()
    };
    let number = |cell: &Data| match cell {
        Data::Float(n) => *n,
        Data::Empty => 0.0,
        other => panic!("{other:?}"),
    };
    let last = rows.last().unwrap();
    assert_eq!(number(last.last().unwrap()), sum(&|_| true), "the grand total");
    // One cell in the middle: the first product in the first month.
    let (region, product) = (rows[2][0].to_string(), rows[2][1].to_string());
    let january = |r: &Json| r[1].as_str().unwrap().starts_with("2025-01");
    let expected = sum(&|r| r[0] == region.as_str() && r[2] == product.as_str() && january(r));
    assert_eq!(number(&rows[2][2]), expected, "{region} {product}");
}

#[test]
fn values_keep_their_types() {
    let columns =
        [("d", "date"), ("t", "date_time"), ("n", "decimal"), ("i", "integer"), ("b", "boolean")];
    let values = json!([
        ["2026-02-03", "2026-02-03 12:00:00", "12.50", 7, true],
        ["1850-01-01", null, "12345678901234.567890", 9_007_199_254_740_993_i64, null],
    ]);
    let items = table(&[
        ("=fields.d", None),
        ("=fields.t", None),
        ("=fields.n", None),
        ("=fields.i", None),
        ("=fields.b", None),
        ("=1 / 3", None),
        ("=0.256", Some("P1")),
    ]);
    let (sheets, exported) = sheets(&report(json!([items])), &data(&columns, values));
    let rows = &sheets[0].1;
    let serial = |c: &Data| match c {
        Data::DateTime(d) => d.as_f64(),
        other => panic!("{other:?}"),
    };
    assert_eq!((serial(&rows[0][0]), serial(&rows[0][1])), (46056.0, 46056.5));
    assert_eq!(rows[0][2..5], [Data::Float(12.5), Data::Float(7.0), Data::Bool(true)]);
    assert!(matches!(rows[0][5], Data::Float(n) if (n - 1.0 / 3.0).abs() < 1e-15));
    assert_eq!(rows[0][6], Data::Float(0.256), "Excel itself shows this as 25.6%");
    // What Excel would change is kept as text instead.
    assert_eq!(rows[1][0], Data::String("01/01/1850".into()));
    assert_eq!(rows[1][2], Data::String("12345678901234.567890".into()));
    assert_eq!(rows[1][3], Data::String("9007199254740993".into()));
    assert_eq!(exported.warnings.len(), 1);
    assert_eq!(exported.warnings[0].count, 3);
}

#[test]
fn dates_hold_no_more_than_the_pages_show() {
    let formats =
        ["MMM yyyy", "yyyy", "dddd, MMMM yyyy", "'day' MMM yyyy", "t", "d", "D", "g", "yyyy-MM-dd"];
    let texts: Vec<_> = formats.iter().map(|f| ("=fields.t", Some(*f))).collect();
    let data = data(&[("t", "date_time")], json!([["2026-02-03 14:05:00"]]));
    let mut report = report(json!([table(&texts)]));
    report.locale.language = "en-US".into();
    assert_eq!(
        csv(&report, &data).trim_end(),
        "Feb 2026,2026,\"Tuesday, February 2026\",day Feb 2026,2:05 PM,2026-02-03,2026-02-03,\
         2026-02-03 14:05:00,2026-02-03"
    );
}

#[test]
fn text_never_becomes_a_formula() {
    let texts = json!([["=1+1"], ["@SUM(A1)"], ["-5"], ["+x"], ["plain, \"quoted\""], ["-"]]);
    let data = data(&[("k", "text")], texts);
    let report = report(json!([table(&[("=fields.k", None), ("=-5", None)])]));
    let (sheets, _) = sheets(&report, &data);
    assert_eq!(sheets[0].1[0][0], Data::String("=1+1".into()));
    assert_eq!(
        csv(&report, &data).split("\r\n").collect::<Vec<_>>(),
        [
            "'=1+1,-5",
            "'@SUM(A1),-5",
            "-5,-5",
            "'+x,-5",
            "\"plain, \"\"quoted\"\"\",-5",
            "'-,-5",
            ""
        ]
    );
}

#[test]
fn only_what_the_report_shows_is_exported() {
    let mut hidden = table(&[("=fields.k", None), ("=fields.n", None)]);
    hidden["column_groups"] = json!([{}, {"visible": "=false"}]);
    hidden["filter"] = "fields.n < 3".into();
    let mut gone = table(&[("=`secret ${fields.n}`", None)]);
    gone["name"] = "Gone".into();
    gone["visible"] = "=1 > 2".into();
    let text = csv(&report(json!([hidden, gone])), &rows(&[("a", 1), ("b", 2), ("c", 3)]));
    assert_eq!(text, "a\r\nb\r\n");
}

#[test]
fn group_names_repeat_and_tables_follow_each_other() {
    let mut grouped = table(&[("=fields.n", None)]);
    grouped["row_header_widths"] = json!([20000]);
    grouped["row_groups"] = json!([{"group": {"name": "K", "by": ["fields.k"]},
        "header": {"content": {"type": "text", "text": "=fields.k"}},
        "children": [{"group": {"name": "Row"}}]}]);
    let mut second = table(&[("Count", None), ("=count()", None)]);
    second["name"] = "t".into();
    second["y"] = 20000.into();
    second["row_groups"] = json!([{}]);
    let report = report(json!([second, grouped]));
    let data = rows(&[("a", 1), ("b", 2), ("a", 3)]);
    assert_eq!(csv(&report, &data), "a,1\r\na,3\r\nb,2\r\n\r\nCount,3\r\n");
    let (sheets, _) = sheets(&report, &data);
    let names: Vec<_> = sheets.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["T", "t (2)"]);
}

#[test]
fn free_layouts_become_one_cell() {
    let text = |y: i64, text: &str| {
        json!({"type": "text", "name": format!("X{y}"), "x": 0, "y": y,
        "width": 9000, "height": 4000, "text": text})
    };
    let mut one = table(&[("", None), ("", None)]);
    let cells = one["rows"][0]["cells"].as_array_mut().unwrap();
    cells[0]["content"] =
        json!({"type": "rectangle", "items": [text(5000, "below"), text(0, "=fields.k")]});
    cells[1]["content"] = json!({"type": "rectangle", "items": [text(9000, "=fields.n")]});
    let (sheets, _) = sheets(&report(json!([one])), &rows(&[("a", 1)]));
    assert_eq!(sheets[0].1, [[Data::String("a\nbelow".into()), Data::Float(1.0)]]);
}

#[test]
fn a_report_without_tables_says_so() {
    let error = export(&report(json!([])), &rows(&[]), false).unwrap_err();
    assert!(error.to_string().contains("no table"), "{error}");
    let mut empty = table(&[("=fields.k", None)]);
    empty["no_rows_text"] = "Nothing".into();
    assert_eq!(csv(&report(json!([empty])), &rows(&[])), "Nothing\r\n");
}

#[test]
fn a_matrix_cannot_fill_the_memory() {
    let records: Vec<_> = (0..1450).map(|i| json!([i.to_string(), i])).collect();
    let mut matrix = table(&[("", None)]);
    matrix["rows"][0]["cells"] = json!([{}]);
    matrix["column_groups"] = json!([{"group": {"name": "K", "by": ["fields.k"]}}]);
    let data = data(&[("k", "text"), ("n", "integer")], json!(records));
    let error = export(&report(json!([matrix])), &data, true).unwrap_err();
    assert!(error.to_string().contains("2 million cells"), "{error}");
}

#[test]
fn files_are_reproducible() {
    let (report, data) = fixture("grouped");
    let bytes = || export(&report, &data, false).unwrap().bytes;
    assert!(bytes() == bytes());
}

#[test]
fn parts_of_a_text_are_one_cell() {
    let mut table = table(&[("", None)]);
    table["rows"][0]["cells"][0]["content"]["parts"] =
        json!([{"text": "=fields.k"}, {"text": ": "}, {"text": "=fields.n", "format": "N2"}]);
    assert_eq!(
        csv(&report(json!([table])), &rows(&[("a", 1), ("b", 2)])),
        "a: 1.00\r\nb: 2.00\r\n"
    );
}

#[test]
fn a_table_in_a_cell_has_a_sheet_of_its_own() {
    let mut inner = table(&[("=fields.n", None)]);
    inner["dataset"] = json!("L");
    inner["filter"] = json!("fields.k == outer.k");
    inner["no_rows_text"] = json!("Nothing");
    let cell = |text: &str| json!({"content": {"type": "text", "text": text}});
    inner["rows"] = json!([{"height": 6000, "cells": [cell("Amount")]}, inner["rows"][0]]);
    inner["row_groups"] = json!([{"repeat": true}, {"group": {"name": "Line"}}]);
    let mut outer = table(&[("=fields.k", None), ("", None)]);
    let mut row = outer["rows"][0].clone();
    row["cells"][1] = content(inner);
    outer["rows"] = json!([{"height": 6000, "cells": [cell("Order"), cell("Items")]}, row]);
    outer["row_groups"] = json!([{"repeat": true}, {"group": {"name": "Row"}}]);
    let mut report = report(json!([outer]));
    report.datasets.push(serde_json::from_value(json!({"name": "L"})).unwrap());
    let mut data = rows(&[("a", 0), ("b", 0), ("c", 0)]);
    data["L"] = rows(&[("a", 1), ("a", 2), ("c", 3)])["D"].clone();
    assert_eq!(
        csv(&report, &data),
        "Order,Items\r\na,\r\nb,\r\nc,\r\n\r\nOrder,Amount\r\na,1\r\na,2\r\nc,3\r\n"
    );
    let (sheets, _) = sheets(&report, &data);
    assert_eq!(sheets.iter().map(|s| &*s.0).collect::<Vec<_>>(), ["T", "T, row 2, column 2"]);

    // In a group, its value leads.
    let mut grouped = serde_json::to_value(&report).unwrap();
    grouped["body"]["items"][0]["row_groups"][1]["group"]["by"] = json!(["fields.k"]);
    let grouped = serde_json::from_value(grouped).unwrap();
    assert!(csv(&grouped, &data).ends_with("\r\n\r\nRow,Amount\r\na,1\r\na,2\r\nc,3\r\n"));
}
