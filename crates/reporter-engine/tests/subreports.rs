//! Reports inside reports: what they are given, how they flow, and how they fail.

mod common;

use common::{content, input, report, rows};
use reporter_engine::model::Report;
use reporter_engine::text::Fonts;
use reporter_engine::value::{DataTable, Value};
use reporter_engine::{Input, Library, Opened, ParamValue, RenderError};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// Has reports by id. Each gets the rows of `D` whose `k` is the parameter `k`.
struct Shelf {
    reports: Vec<(&'static str, Json)>,
    asked: Mutex<Vec<String>>,
}

#[derive(Clone)]
struct Shared(Arc<Shelf>);

impl Library for Shared {
    fn open(&self, id: &str, params: BTreeMap<String, ParamValue>) -> Result<Opened, RenderError> {
        self.0.asked.lock().unwrap().push(format!("{id} {params:?}"));
        let found = self.0.reports.iter().find(|(name, _)| *name == id);
        let (_, json) = found.ok_or_else(|| RenderError::Export("it was deleted".into()))?;
        let all = rows(&[("a", 1), ("a", 2), ("b", 3)]);
        let table = DataTable::from_json(&all["D"]).unwrap();
        let kept = table.rows().iter().filter(|r| match params.get("k") {
            Some(ParamValue::One(k)) => r[0] == *k,
            _ => true,
        });
        let table = DataTable::new(table.columns().to_vec(), kept.cloned().collect()).unwrap();
        Ok(Opened {
            report: Arc::new(serde_json::from_value(json.clone()).unwrap()),
            data: [("D".to_owned(), table)].into(),
            params,
            assets: Default::default(),
            library: Some(Arc::new(self.clone())),
        })
    }
}

fn shelf(reports: Vec<(&'static str, Json)>) -> Shared {
    Shared(Arc::new(Shelf { reports, asked: Mutex::default() }))
}

fn with<'a>(data: &Json, fonts: &'a Fonts, library: &Shared) -> Input<'a> {
    Input { library: Some(Arc::new(library.clone())), ..input(data, fonts) }
}

fn layout(report: &Report, data: &Json, library: &Shared) -> Result<common::Out, RenderError> {
    let fonts = Fonts::bundled();
    reporter_engine::layout(report, with(data, &fonts, library))
        .map(|(list, warnings)| common::Out { list, warnings })
}

fn definition(items: Json) -> Json {
    serde_json::to_value(report(items)).unwrap()
}

fn text(name: &str, y: i64, text: &str) -> Json {
    json!({"type": "text", "name": name, "x": 0, "y": y, "width": 50000, "height": 6000,
           "text": text, "style": {"padding": 0}})
}

fn inside(name: &str, y: i64, id: &str, parameters: Json) -> Json {
    json!({"type": "subreport", "name": name, "x": 0, "y": y, "width": 80000, "height": 10000,
           "report": id, "parameters": parameters})
}

/// A title, and a row of 6 mm for each record.
fn list() -> Json {
    let cell = json!({"content": {"type": "text", "text": "=fields.n", "style": {"padding": 0}}});
    let table = json!({"type": "tablix", "name": "List", "x": 0, "y": 6000, "width": 50000,
        "height": 6000, "dataset": "D", "columns": [50000],
        "rows": [{"height": 6000, "cells": [cell]}], "row_groups": [{"group": {"name": "Row"}}]});
    let mut inner = definition(json!([text("Title", 0, "=\"about \" + params.k"), table]));
    inner["parameters"] = json!([{"name": "k", "type": "text"}]);
    inner["page_header"] = json!({"height": 5000, "items": [text("Header", 0, "not shown")]});
    inner
}

/// A table of `k`, with a report in the second column.
fn each(item: Json) -> Report {
    let cells = json!([{"content": {"type": "text", "text": "=fields.k", "style": {"padding": 0}}},
        {"content": {"type": "rectangle", "items": [item]}}]);
    report(json!([{"type": "tablix", "name": "T", "x": 0, "y": 0, "width": 100000, "height": 6000,
        "dataset": "D", "columns": [20000, 80000], "rows": [{"height": 6000, "cells": cells}],
        "row_groups": [{"group": {"name": "Each"}}]}]))
}

#[test]
fn a_report_pushes_down_what_is_below_it() {
    let library = shelf(vec![("list", list())]);
    let outer = report(json!([
        inside("Sub", 2000, "list", json!({"k": "=\"a\""})),
        text("Below", 12000, "below")
    ]));
    let out = layout(&outer, &rows(&[]), &library).unwrap();
    assert_eq!(out.warnings, []);
    assert_eq!(out.texts(), [["about a", "1", "2", "below"]]);
    assert_eq!(out.find("below").1 - out.find("about a").1, 3 * 6000);
}

#[test]
fn each_row_gives_its_own_values() {
    let library = shelf(vec![("list", list())]);
    let outer = each(inside("Sub", 0, "list", json!({"k": "=fields.k"})));
    let data = rows(&[("a", 0), ("b", 0), ("b", 0), ("c", 0)]);
    let out = layout(&outer, &data, &library).unwrap();
    let expected =
        ["a", "about a", "1", "2", "b", "about b", "3", "b", "about b", "3", "c", "about c"];
    assert_eq!(out.texts(), [expected]);
    assert_eq!(library.0.asked.lock().unwrap().len(), 3, "the same one is not loaded twice");

    let fonts = Fonts::bundled();
    let csv = reporter_engine::export(&outer, with(&data, &fonts, &library), true).unwrap().bytes;
    let csv = String::from_utf8(csv).unwrap();
    let (_, inner) = csv.split_once("\r\n\r\n").unwrap();
    assert_eq!(inner, "a,1\r\na,2\r\nb,3\r\nb,3\r\n");
}

#[test]
fn a_long_report_goes_on_over_pages() {
    let many: Vec<_> =
        (0..40).map(|i| text(&format!("T{i}"), i * 6000, &format!("t{i}"))).collect();
    let library = shelf(vec![("long", definition(json!(many)))]);
    let outer = report(json!([inside("Sub", 0, "long", json!({}))]));
    let out = layout(&outer, &rows(&[]), &library).unwrap();
    assert_eq!(out.texts().len(), 3);
    assert_eq!(out.texts().concat().len(), 40);
    // In a cell too, without a line of text being cut.
    let out = layout(&each(inside("Sub", 0, "long", json!({}))), &rows(&[("a", 0)]), &library);
    let texts = out.unwrap().texts();
    assert_eq!((texts.len(), texts.concat().len()), (3, 41), "{texts:?}");
}

#[test]
fn values_keep_their_kind() {
    let library = shelf(vec![("list", list())]);
    let values = json!({"k": "=()", "n": "=1 + 1", "many": "=[1, 2]", "text": "5"});
    layout(&report(json!([inside("Sub", 0, "list", values)])), &rows(&[]), &library).unwrap();
    let given: BTreeMap<String, ParamValue> = [
        ("k", ParamValue::One(Value::Null)),
        ("n", ParamValue::One(Value::Int(2))),
        ("many", ParamValue::Many(vec![Value::Int(1), Value::Int(2)])),
        ("text", ParamValue::One(Value::Text("5".into()))),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value))
    .collect();
    assert_eq!(*library.0.asked.lock().unwrap(), [format!("list {given:?}")]);
}

#[test]
fn what_goes_wrong_names_the_report() {
    let mut broken = list();
    broken["body"]["items"][0]["text"] = json!("=nothing()");
    let itself = definition(json!([inside("Again", 0, "itself", json!({}))]));
    let library = shelf(vec![("broken", broken), ("itself", itself)]);
    let fails = |id: &str, values: Json| {
        let outer = report(json!([inside("Sub", 0, id, values)]));
        match layout(&outer, &rows(&[]), &library) {
            Err(RenderError::Invalid(problems)) => problems[0].component.clone(),
            Err(e) => e.to_string(),
            Ok(_) => panic!("{id} did not fail"),
        }
    };
    assert_eq!(fails("gone", json!({})), "Sub: it was deleted");
    assert_eq!(fails("broken", json!({})), "Sub, Title");
    let deep = fails("itself", json!({}));
    assert!(deep.starts_with("Sub, Again") && deep.ends_with("too deeply"), "{deep}");
    // It would go on with a value of its own, which can show more than intended.
    let value = fails("broken", json!({"k": "=1 / 0"}));
    assert!(value.starts_with("Sub: the value for k:"), "{value}");

    let outer = report(json!([inside("Sub", 0, "list", json!({}))]));
    let without = common::try_layout(&outer, &rows(&[])).unwrap_err().to_string();
    assert_eq!(without, "Sub: other reports cannot be shown here");
}

#[test]
fn where_a_report_can_be() {
    let problems = |report: &Report| {
        let problems = reporter_engine::check(report, &Fonts::bundled());
        problems.into_iter().map(|p| p.message).collect::<Vec<_>>()
    };
    let mut outer = report(json!([inside("Sub", 0, "", json!({"k": "=fields."}))]));
    assert_eq!(problems(&outer).len(), 2);
    outer.page_header = serde_json::from_value(
        json!({"height": 10000, "items": [inside("Head", 0, "x", json!({}))]}),
    )
    .unwrap();
    assert!(problems(&outer).iter().any(|p| p.contains("page header")), "{:?}", problems(&outer));
    // Straight in a cell, as a script may put it.
    let library = shelf(vec![("list", list())]);
    let mut json = serde_json::to_value(each(inside("Sub", 0, "x", json!({})))).unwrap();
    json["body"]["items"][0]["rows"][0]["cells"][1] =
        content(inside("Sub", 0, "list", json!({"k": "=fields.k"})));
    let direct: Report = serde_json::from_value(json).unwrap();
    assert_eq!(direct.subreports().len(), 1);
    let out = layout(&direct, &rows(&[("b", 0)]), &library).unwrap();
    assert_eq!(out.texts(), [["b", "about b", "3"]]);
}

#[test]
fn without_data_a_box_stands_in() {
    let outer = report(json!([inside("Sub", 0, "list", json!({"k": "=fields.k"}))]));
    let fonts = Fonts::bundled();
    let (list, _) = reporter_engine::outline_layout(&outer, input(&json!({}), &fonts)).unwrap();
    assert_eq!(common::Out { list, warnings: vec![] }.texts(), [["[Sub]"]]);
}
