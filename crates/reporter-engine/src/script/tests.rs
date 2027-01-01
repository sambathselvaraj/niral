use super::*;
use crate::control::{Control, Stop};
use crate::display::Prim;
use crate::text::Fonts;
use crate::value::DataTable;
use crate::value::Value;
use crate::{Input, ParamValue, RenderError, Warning};
use chrono::Utc;
use serde_json::json;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

fn declare(source: &str) -> Result<Report, RenderError> {
    crate::declare(source, "Test", Utc::now(), &Arc::default())
}

/// The problem as a person reads it, with its line.
fn problem<T: std::fmt::Debug>(result: Result<T, RenderError>) -> String {
    match result.unwrap_err() {
        RenderError::Invalid(problems) => {
            format!("{}: {}", problems[0].line, problems[0].message)
        }
        other => other.to_string(),
    }
}

fn data(rows: Json) -> HashMap<String, DataTable> {
    let columns = json!([{"name": "who", "type": "text"}, {"name": "n", "type": "integer"},
        {"name": "price", "type": "decimal"}, {"name": "due", "type": "date"}]);
    let table = DataTable::from_json(&json!({"columns": columns, "rows": rows})).unwrap();
    HashMap::from([("Lines".to_string(), table)])
}

fn input(fonts: &Fonts, rows: Json) -> Input<'_> {
    Input {
        data: data(rows),
        params: BTreeMap::from([("title".into(), ParamValue::One(Value::Text("=1 + 1".into())))]),
        assets: HashMap::new(),
        fonts,
        user: "someone".into(),
        run_at: "2026-03-05T09:30:00Z".parse().unwrap(),
        control: Arc::default(),
        library: None,
    }
}

const DECLARED: &str = "report.page = #{ width: mm(120), height: mm(120), margin_top: mm(10),
    margin_right: mm(10), margin_bottom: mm(10), margin_left: mm(10) };
report.add_parameter(#{ name: \"title\", type: \"text\" });
report.add_dataset(#{ name: \"Lines\" });\n";

fn scripted(layout: &str) -> Result<Report, RenderError> {
    declare(&format!("{DECLARED}fn layout(report, params, data) {{\n{layout}\n}}"))
}

fn run(layout: &str, rows: Json) -> Result<(Vec<Vec<String>>, Vec<Warning>), RenderError> {
    let (list, warnings) = crate::layout(&scripted(layout)?, input(&Fonts::bundled(), rows))?;
    let mut pages = Vec::new();
    for page in &list.pages {
        let mut texts = Vec::new();
        page.prims.iter().for_each(|p| {
            p.each(&mut |p| {
                if let Prim::Text { text, line, .. } = p {
                    texts.push(text.line_text(*line).trim_end().to_owned());
                }
            });
        });
        pages.push(texts);
    }
    Ok((pages, warnings))
}

fn texts(layout: &str, rows: Json) -> Vec<Vec<String>> {
    let (pages, warnings) = run(layout, rows).unwrap();
    assert_eq!(warnings, []);
    pages
}

/// Written as a script or in short and made again, the report must be exactly the same.
pub(crate) fn round_trip(report: &Report) {
    let short = write_definition(report);
    assert_eq!(read_definition(&short).as_ref(), Ok(report), "{short}");
    let source = write(report);
    let declared = crate::declare(&source, &report.name, Utc::now(), &Arc::default())
        .unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    assert_eq!(declared.parameters, report.parameters, "{source}");
    assert_eq!(declared.datasets, report.datasets, "{source}");
    let info = crate::expr::RunInfo {
        report_name: report.name.clone(),
        user: Default::default(),
        run_at: Utc::now().naive_utc(),
        params: BTreeMap::new(),
    };
    let locale = crate::format::Locale::new(&report.locale).unwrap();
    let built = build(&declared, &source, info, &locale, &[], &Arc::default(), None)
        .unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let mut expected = report.clone();
    expected.script = expected.script.trim().to_owned();
    assert_eq!(plain(built), expected, "{source}");
}

fn saved(name: &str) -> Report {
    let path = format!("{}/../../fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn scripts_make_the_same_report() {
    for name in ["charts", "grouped", "invoice", "matrix"] {
        round_trip(&saved(name));
    }
}

/// Every property has another value than usual.
#[test]
fn scripts_keep_every_property() {
    let awkward = "\"quotes\", `ticks`, ${x}, \\ \"# \"## and\nlines\r\n\ttabs, நிரல் \u{7f}";
    let border = |c: &str| json!({"width": 353, "color": c});
    let style = json!({
        "font": "mono", "size": 8.1, "bold": true, "italic": "=fields.n > 1", "color": "=\"#fff\"",
        "background": "#123456", "align": "justify", "valign": "bottom", "padding": 12345,
        "border": {"top": border("#111111"), "right": null, "bottom": border("=\"#222222\""), "left": border("#000000")}
    });
    let text = json!({"type": "text", "text": awkward, "format": "N2", "style": style});
    let named = |mut item: Json, name: &str| {
        let more = json!({"name": name, "x": 1, "y": 70001, "width": 5, "height": 999});
        item.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        item
    };
    let mut hidden = named(text.clone(), "b");
    hidden["visible"] = json!("=false");
    let mut deep = named(json!({"type": "line", "thickness": 7, "color": "=\"#abc\""}), "deep");
    deep["visible"] = json!(false);
    for i in 0..8 {
        deep = named(
            json!({"type": "rectangle", "background": "#ffffff", "border": {}, "items": [deep]}),
            &format!("r{i}"),
        );
    }
    let chart = json!({
        "type": "chart", "dataset": "D", "filter": "=fields.n > 0", "form": "bar",
        "category": "fields.k", "category_format": "yyyy", "category_filter": "count() > 1",
        "top": {"by": "sum(fields.n)", "count": 12.5, "percent": true},
        "sort": [{"by": "sum(fields.n)", "descending": true}], "series": "=fields.s",
        "values": [{"value": "sum(fields.n)", "label": "N"}], "format": "N0", "title": "=\"T\"",
        "legend": "right", "stacked": true, "show_values": true, "other_label": "Rest",
        "colors": ["#010203"], "text_size": 7.3, "no_rows_text": "= none"
    });
    let cell = |content: Json| json!({"col_span": 1, "content": content});
    let member = json!({
        "group": {"name": "G", "by": ["fields.k"], "sort": [{"by": "=fields.k", "descending": true}],
            "filter": "count() > 1", "top": {"by": "count()", "count": "=1 + 2", "smallest": true}},
        "header": cell(text.clone()), "visible": "=true", "keep_together": true, "page_break": "between",
        "children": [{"repeat": true, "visible": false, "header": {}}, {"group": {"name": "D2"}}]
    });
    let tablix = json!({
        "type": "tablix", "dataset": "D", "filter": "fields.n > 0", "top": {"by": "fields.n", "count": 5}, "columns": [20000, 12345],
        "rows": [
            {"height": 6000, "cells": [{"col_span": 2, "content": text}, {}]},
            {"height": 0, "cells": [cell(json!({"type": "barcode", "value": "=text(1)", "symbology": "ean13"})),
                cell(json!({"type": "image", "source": "=\"a\"", "fit": "stretch"}))]}
        ],
        "row_groups": [member], "column_groups": [{}, {"header": {"col_span": 1, "content": null}}],
        "row_header_widths": [10000], "column_header_heights": [5000],
        "corner": cell(json!({"type": "rectangle", "items": [named(chart.clone(), "in corner")]})),
        "no_rows_text": ""
    });
    let mut new_page = named(tablix, "t");
    new_page["new_page"] = json!(true);
    let filter = |test: &str, value: Json| {
        json!({"table": "a", "column": "c", "type": "date_time",
        "zoned": true, "test": test, "value": value, "optional": true})
    };
    let report = json!({
        "schema_version": 1, "name": awkward,
        "page": {"width": 100001, "height": 200000, "margin_top": 0, "margin_right": 1, "margin_bottom": 2, "margin_left": 3},
        "locale": {"language": "de-DE", "currency": "EUR", "time_zone": "Asia/Kolkata"},
        "parameters": [
            {"name": "a", "label": "A", "type": "integer", "multi": true, "required": true, "default": [1, 2]},
            {"name": "b", "type": "date", "default": "=today()"},
            {"name": "c", "type": "boolean", "default": false, "options": {"from": "list", "items": [
                {"value": null, "label": ""}, {"value": false, "label": "no"}, {"value": 1.5, "label": "=x"}]}},
            {"name": "d", "type": "text", "options": {"from": "dataset", "dataset": "D", "value": "k", "label": "n"}},
            {"name": "e", "type": "text", "options": {"from": "list", "items": []}}
        ],
        "datasets": [
            {"name": "D", "column_types": [{"name": "k", "type": "text"}], "transform": awkward,
             "source": {"type": "manual", "columns": [{"name": "width", "type": "decimal"}],
                "rows": [[null], [1.0], [-2.25], [12000], [awkward], ["=x"], [true], [false]]}},
            {"name": "Q", "source": {"type": "query", "connection": "c", "sql": "SELECT \"a\"\nWHERE x = :a\n"}},
            {"name": "F", "source": {"type": "file", "id": "f", "sheet": "S", "path": "a.b"}},
            {"name": "S", "source": {"type": "shared", "id": "s"}},
            {"name": "T", "source": {"type": "tables", "connection": "c", "tables": [
                {"id": "a", "schema": "public", "name": "t"},
                {"id": "b", "name": "u", "join": {"required": true, "on": [{"column": "x", "to": {"table": "a", "column": "y"}}]}}],
                "columns": [{"table": "a", "column": "c", "name": "C"}],
                "filters": [filter("is", json!({"fixed": false})), filter("one_of", json!({"fixed": [1, "2"]})),
                    filter("is_not", json!({"parameter": "a"})), filter("empty", json!(null))],
                "any": true, "distinct": true, "sort": [{"table": "a", "column": "c", "descending": true}]}}
        ],
        "script": "// A remark.\n\n// Net.\nfn net(a) { `${a}` }\n\n/* } */\nfn b() { \"}\" }",
        "page_header": {"height": 10000, "items": [named(json!({"type": "image", "source": ""}), "i")]},
        "body": {"height": 5, "items": [new_page, hidden, deep, named(chart, "c")]},
        "page_footer": {"height": 1, "items": []}
    });
    round_trip(&serde_json::from_value(report).unwrap());
}

#[test]
fn definitions_in_short() {
    let report = saved("invoice");
    let short = write_definition(&report);
    let long = serde_json::to_string_pretty(&report).unwrap();
    assert!(short.len() * 3 < long.len() * 2 && !short.contains("\"visible\""), "{short}");

    let refused = |from: &str, to: &str| {
        assert!(short.contains(from), "{short}");
        read_definition(&short.replacen(from, to, 1)).unwrap_err()
    };
    let message = refused("\"width\": ", "\"colour\": \"red\", \"width\": ");
    assert!(message.contains("\"colour\"") || message.contains("`colour`"), "{message}");
    assert!(refused("\"body\"", "\"bodies\"").contains("bodies"));
    assert!(refused("{", "{{").contains("line 1"));
}

#[test]
fn definitions_without_a_script_stay_as_they_were() {
    let json = serde_json::to_value(saved("invoice")).unwrap();
    assert!(json.get("design").is_none());
    assert!(json["body"]["items"][0].get("new_page").is_none());
}

#[test]
fn a_page_with_two_tables_for_each_customer() {
    let pages = texts(
        r##"
        fn_free(report, data);
        let y = 0;
        for who in data.Lines.distinct("who") {
            let mine = data.Lines.matching("who", who);
            report.body.add(#{ type: "text", y: y, width: mm(100), height: mm(8), new_page: true,
                text: `${who}: ${mine.len()} of ${data.Lines.len}` });
            // Next to the title, so it has to change pages with it.
            report.body.add(#{ type: "text", x: mm(50), y: y, width: mm(40), height: mm(8), text: "beside" });
            for column in ["n", "price"] {
                y += mm(20);
                report.body.add(table(column, who, y));
            }
            y += mm(20);
        }
    }
    fn fn_free(report, data) {
        for row in data.Lines { if row.n == 99 { throw "never"; } }
    }
    fn table(column, who, y) {
        #{ type: "tablix", y: y, width: mm(30), height: mm(6), dataset: "Lines",
           filter: expr("fields.who == " + quoted(who)), columns: [mm(100) / 3],
           rows: [#{ height: mm(6), cells: [#{ content: #{ type: "text", text: expr("twice(fields." + column + ")") } }] }],
           row_groups: [#{ group: #{ name: "g" + y } }] }
    }
    fn twice(x) { x * 2
        "##,
        json!([["A \"x\"", 1, "1.5", null], ["B", 2, "2", null], ["A \"x\"", 3, "0.25", null]]),
    );
    let page = |texts: &[&str]| texts.iter().map(|t| t.to_string()).collect::<Vec<_>>();
    assert_eq!(pages[0], page(&["A \"x\": 2 of 3", "beside", "2", "6", "3.0", "0.50"]));
    assert_eq!(pages[1], page(&["B: 1 of 3", "beside", "4", "4"]));
    assert_eq!(pages.len(), 2);
}

/// Text that starts with `=` must not become code just because it came from somewhere else.
#[test]
fn values_are_never_code() {
    let pages = texts(
        r##"
        let row = data.Lines[0];
        let at = #{ width: mm(90), height: mm(5) };
        report.body.add(at + #{ type: "text", y: 0, text: params.title });
        report.body.add(at + #{ type: "text", y: mm(6), text: row.who });
        report.body.add(at + #{ type: "text", y: mm(12), text: "= fixed" });
        report.body.add(at + #{ type: "text", y: mm(18), text: expr("1 + 1") });
        report.body.add(at + #{ type: "text", y: mm(24), text: expr(quoted(row.who) + " + \"!\"") });
        report.body.add(at + #{ type: "text", y: mm(30), text: row.n, format: "N2" });
        report.body.add(at + #{ type: "text", y: mm(36), text: row.due, format: "yyyy" });
        report.body.add(at + #{ type: "text", y: mm(42), text: -row.price });
        report.body.add(at + #{ type: "text", y: mm(48), text: "\x01still text" });
        "##,
        json!([["=lookup(1, \"Lines\", \"n\", \"who\")", 1200, "1.10", "2026-02-03"]]),
    );
    let cell = "=lookup(1, \"Lines\", \"n\", \"who\")";
    let bang = format!("{cell}!");
    let expected =
        ["=1 + 1", cell, "= fixed", "2", &bang, "1,200.00", "2026", "-1.10", "still text"];
    assert_eq!(pages[0], expected);
}

#[test]
fn explains_mistakes() {
    let item = |more: &str| {
        format!("report.body.add(#{{ type: \"text\", name: \"T\", width: 1, height: 1, {more} }});")
    };
    for (layout, expected) in [
        (item("colour: \"red\""), "6: T: there is no property \"colour\" here"),
        (
            "report.body.add(#{ type: \"text\", name: expr(\"1\"), width: 1, height: 1 });".into(),
            "6: 1: \"name\" cannot be an expression",
        ),
        (item("format: expr(\"1\")"), "6: T: \"format\" cannot be an expression"),
        (item("style: #{ bald: true }"), "6: T: unknown field `bald`"),
        ("report.body.add(#{ type: \"text\", width: 1 });".into(), "6: Text 1: missing field `height`"),
        ("report.body.add(#{ type: \"tablix\", width: 1, height: 1, dataset: \"Lines\", columns: [], rows: [], row_groups: [], filter: \"x\" });".into(),
            "6: Table 1: this has to be an expression: expr(\"x\")"),
        ("\n\ndata.Missing;".into(), "8: there is no dataset \"Missing\""),
        ("data.Lines[0].nope;".into(), "6: there is no field \"nope\""),
        ("data.Lines[-1];".into(), "6: there is no row -1"),
        ("params.nope;".into(), "6: there is no parameter \"nope\""),
        ("report.add_dataset(#{ name: \"X\" });".into(), "6: datasets can only be set outside"),
        ("report.locale = #{};".into(), "6: the locale can only be set outside"),
        ("while true { report.body.add(#{ type: \"line\", width: 1, height: 0, thickness: 1 }); }".into(),
            "6: a report can have at most 10000"),
        ("nope();".into(), "6: there is no function \"nope\""),
    ] {
        let found = problem(run(&layout, json!([["a", 1, "1", null]])));
        assert!(found.contains(expected), "{layout}\n{found}");
    }
    for (source, expected) in [
        ("report.body.add(#{});", "0: the script needs a function fn layout"),
        ("report.body.height = 5;\nfn layout(a, b, c) {}", "1: the page can only be filled inside"),
        (
            "report.add_parameter(#{ name: \"a\", type: \"txt\" });\nfn layout(a, b, c) {}",
            "1: a: unknown variant `txt`",
        ),
        ("params.x;\nfn layout(a, b, c) {}", "1: Undefined variable: params"),
        ("fn layout(a, b, c) {\n  let x = ;\n}", "2: "),
    ] {
        let found = problem(declare(source));
        assert!(found.contains(expected), "{source}\n{found}");
    }
}

#[test]
fn endless_scripts_stop() {
    let soon = || Arc::new(Control::with_deadline(Instant::now() + Duration::from_millis(200)));
    let source = "while true {}\nfn layout(a, b, c) {}";
    let stopped = crate::declare(source, "", Utc::now(), &soon()).unwrap_err();
    assert!(matches!(stopped, RenderError::Stopped(Stop::TimedOut)), "{stopped:?}");
    let fonts = Fonts::bundled();
    let input = Input { control: soon(), ..input(&fonts, json!([])) };
    let stopped = crate::render(&scripted("while true {}").unwrap(), input).unwrap_err();
    assert!(matches!(stopped, RenderError::Stopped(Stop::TimedOut)), "{stopped:?}");
    // Checking runs nothing.
    let report = Report { design: Some(source.into()), ..empty_report("") };
    assert_eq!(crate::check(&report, &fonts), []);
}

#[test]
fn a_design_can_be_taken_out_of_its_script() {
    let source = "for row in data.Lines {
            report.body.add(#{ type: \"text\", y: mm(6) * row.n, width: mm(20), height: mm(6), text: expr(\"net(1)\") });
        }
    }
    fn net(a) { a + 1 ";
    let fonts = Fonts::bundled();
    let rows = json!([["a", 0, null, null], ["b", 1, null, null]]);
    let made = crate::design(&scripted(source).unwrap(), input(&fonts, rows.clone())).unwrap();
    assert_eq!(made.design, None);
    assert_eq!(made.script, "fn net(a) { a + 1 \n}");
    let names: Vec<_> = made.body.items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["Text 1", "Text 2"]);
    assert_eq!(crate::layout(&made, input(&fonts, rows)).unwrap().1, []);
}

/// All engines share one list of known functions, made from whichever comes first.
#[test]
fn stand_ins_bring_no_new_functions() {
    let info = crate::expr::RunInfo {
        report_name: String::new(),
        user: Default::default(),
        run_at: Utc::now().naive_utc(),
        params: BTreeMap::new(),
    };
    let locale = crate::format::Locale::new(&LocaleSettings::default()).unwrap();
    let room = crate::expr::Room::Report;
    let mut engine = crate::expr::engine(&Arc::new(info), &locale, &Arc::default(), room);
    let names = |engine: &Engine| -> HashSet<String> {
        let all = engine.collect_fn_metadata(None, |f| Some(f.metadata.name.to_string()), true);
        all.into_iter().collect()
    };
    let before = names(&engine);
    placeholder::register(&mut engine, HashSet::new());
    let added: Vec<_> = names(&engine).difference(&before).cloned().collect();
    assert_eq!(added, Vec::<String>::new());
}

#[test]
fn values_for_another_report() {
    let of = |parameters: &str| {
        let item = format!(
            "report.body.add(#{{ type: \"subreport\", width: mm(50), height: mm(5), report: \"id\",
                parameters: {parameters} }});"
        );
        let fonts = Fonts::bundled();
        crate::design(&scripted(&item).unwrap(), input(&fonts, json!([])))
    };
    // Each keeps its kind, and a text that looks like code stays a text.
    let made = of("#{ n: 2, d: date(\"2026-01-31\"), none: (), many: [\"a\", 1.5], t: \"=x\",
        e: expr(\"fields.n\") }");
    let made = made.unwrap();
    let given = &made.subreports()[0].parameters;
    let given: Vec<_> = given.iter().map(|(k, v)| format!("{k}: {v}")).collect();
    assert_eq!(
        given,
        [
            "d: =date(\"2026-01-31\")",
            "e: =fields.n",
            "many: =[\"a\", 1.5]",
            "n: =2",
            "none: =()",
            "t: =\"=x\""
        ]
    );
    assert!(problem(of("#{ n: #{ a: 1 } }")).contains("invalid type"));

    let item = json!({"type": "subreport", "name": "S", "x": 0, "y": 0, "width": 9000,
        "height": 9000, "report": "id", "parameters": {"From date": "", "x": "=fields.n", "if": "a",
        "width": "5"}});
    round_trip(
        &serde_json::from_value(json!({"schema_version": 1, "name": "R",
            "datasets": [{"name": "D"}], "body": {"height": 9000, "items": [item]}}))
        .unwrap(),
    );
}

#[test]
fn texts_with_several_looks() {
    let page = "report.body.add(#{ type: \"text\", width: mm(50), height: mm(5), parts: [
        #{ text: \"=1 \" }, #{ text: 12.5, format: \"N2\", bold: true },
        #{ text: expr(\"first(fields.n)\"), color: \"red\" }] });";
    let rows = json!([["a", 7, null, null]]);
    assert_eq!(texts(page, rows), [["=1 12.507"]]);

    let parts = json!([{"text": "A "}, {"text": "=first(fields.n)", "format": "N0", "bold": "=true",
        "size": 12.5, "font": "serif", "color": "=\"red\""}, {"text": "B", "bold": false}]);
    round_trip(
        &serde_json::from_value(json!({"schema_version": 1, "name": "R",
            "datasets": [{"name": "D"}], "body": {"height": 9000, "items": [{"type": "text",
            "name": "T", "x": 0, "y": 0, "width": 9000, "height": 9000, "parts": parts}]}}))
        .unwrap(),
    );
}
