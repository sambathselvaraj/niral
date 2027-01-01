#![allow(dead_code)]

use reporter_engine::display::{DisplayList, Prim};
use reporter_engine::model::Report;
use reporter_engine::text::Fonts;
use reporter_engine::value::DataTable;
use reporter_engine::{Input, RenderError, Warning};
use serde_json::{Value as Json, json};
use std::collections::HashMap;
use std::sync::Arc;

pub fn input<'a>(data: &Json, fonts: &'a Fonts) -> Input<'a> {
    let tables = data.as_object().unwrap().iter();
    Input {
        data: tables.map(|(n, t)| (n.clone(), DataTable::from_json(t).unwrap())).collect(),
        params: Default::default(),
        assets: HashMap::from([("logo.png".into(), Arc::new(fixture_bytes("logo.png")))]),
        fonts,
        user: "tester".into(),
        run_at: "2026-03-05T09:30:00Z".parse().unwrap(),
        control: Default::default(),
        library: None,
    }
}

pub fn fixture_path(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(name)
}

fn fixture_bytes(name: &str) -> Vec<u8> {
    std::fs::read(fixture_path(name)).unwrap()
}

pub fn fixture(name: &str) -> (Report, Json) {
    let report = serde_json::from_slice(&fixture_bytes(&format!("{name}.json"))).unwrap();
    let data = serde_json::from_slice(&fixture_bytes(&format!("{name}.data.json"))).unwrap();
    (report, data)
}

/// A page whose body is exactly 100 mm wide and 100 mm high.
pub fn report(items: Json) -> Report {
    serde_json::from_value(json!({
        "schema_version": 1,
        "name": "Test",
        "page": {"width": 120000, "height": 120000, "margin_top": 10000, "margin_right": 10000,
                 "margin_bottom": 10000, "margin_left": 10000},
        "datasets": [{"name": "D"}],
        "body": {"items": items}
    }))
    .unwrap()
}

/// A component as the content of a cell, which has no name or place of its own.
pub fn content(mut item: Json) -> Json {
    for key in ["name", "x", "y", "width", "height"] {
        item.as_object_mut().unwrap().remove(key);
    }
    json!({"content": item})
}

/// Rows of `k` (text) and `n` (integer).
pub fn rows(rows: &[(&str, i64)]) -> Json {
    json!({"D": {
        "columns": [{"name": "k", "type": "text"}, {"name": "n", "type": "integer"}],
        "rows": rows.iter().map(|(k, n)| json!([k, n])).collect::<Vec<_>>()
    }})
}

pub fn try_layout(
    report: &Report,
    data: &Json,
) -> Result<(DisplayList, Vec<Warning>), RenderError> {
    reporter_engine::layout(report, input(data, &Fonts::bundled()))
}

pub struct Out {
    pub list: DisplayList,
    pub warnings: Vec<Warning>,
}

pub fn layout(report: &Report, data: &Json) -> Out {
    let (list, warnings) = try_layout(report, data).unwrap();
    Out { list, warnings }
}

impl Out {
    /// Everything on a page, with the contents of groups placed on it.
    pub fn prims(&self, page: usize) -> Vec<Prim> {
        let mut out = Vec::new();
        self.list.pages[page].prims.iter().for_each(|p| p.each(&mut |p| out.push(p.clone())));
        out
    }

    /// The text on each page, in drawing order.
    pub fn texts(&self) -> Vec<Vec<String>> {
        let text = |prim: Prim| match prim {
            Prim::Text { text, line, .. } => Some(text.line_text(line).to_owned()),
            _ => None,
        };
        let pages = 0..self.list.pages.len();
        pages.map(|i| self.prims(i).into_iter().filter_map(text).collect()).collect()
    }

    /// Page and top, in micrometres below the top margin, of the first line reading `needle`.
    pub fn find(&self, needle: &str) -> (usize, i64) {
        self.position(needle).unwrap_or_else(|| panic!("\"{needle}\" not found"))
    }

    pub fn position(&self, needle: &str) -> Option<(usize, i64)> {
        (0..self.list.pages.len()).find_map(|i| {
            self.prims(i).into_iter().find_map(|prim| match prim {
                Prim::Text { rect, text, line, .. } if text.line_text(line) == needle => {
                    Some((i, rect.y.0 - 10_000))
                }
                _ => None,
            })
        })
    }
}
