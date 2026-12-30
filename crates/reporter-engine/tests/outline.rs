//! The pages of a report before there is any data.

mod common;

use common::{Out, fixture, input, report};
use reporter_engine::display::Prim;
use reporter_engine::model::Report;
use reporter_engine::text::Fonts;
use serde_json::json;
use std::path::Path;

fn outline(report: &Report) -> Vec<Vec<String>> {
    let fonts = Fonts::bundled();
    let (list, warnings) =
        reporter_engine::outline_layout(report, input(&json!({}), &fonts)).unwrap();
    Out { list, warnings }.texts()
}

#[test]
fn every_sample_has_one() {
    for name in ["invoice", "charts", "grouped", "matrix"] {
        let (report, _) = fixture(name);
        let fonts = Fonts::bundled();
        let pdf = reporter_engine::outline(&report, input(&json!({}), &fonts)).unwrap();
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR"));
        std::fs::write(folder.join(format!("outline-{name}.pdf")), pdf.pdf).unwrap();
        let texts = outline(&report);
        let all = texts.concat().join("\n");
        assert!(all.contains('[') && !all.contains("#Error"), "{name}: {all}");
        assert!(!all.contains("fields") && !all.contains("sum("), "{name}: {all}");
    }
}

#[test]
fn names_fields_but_not_formulas() {
    let text = |name: &str, y: i64, text: &str| {
        json!({"name": name, "type": "text", "x": 0, "y": y, "width": 60000, "height": 5000,
            "text": text})
    };
    let mut hidden = text("Hidden", 50_000, "for nobody");
    hidden["visible"] = json!("=globals.user == \"somebody else\"");
    let mut sometimes = text("Sometimes", 60_000, "for some rows");
    sometimes["visible"] = json!("=fields.n > 1");
    let report = report(json!([
        text("A", 0, "=fields.who"),
        text("B", 10_000, "=if fields[\"unit price\"] > 100 { \"dear\" } else { fields.note }"),
        text("C", 20_000, "=`${sum(fields.n)} of ${sum(fields.n) + 1}`"),
        text("D", 30_000, "=count()"),
        text("E", 40_000, "=1 + 1"),
        hidden,
        sometimes,
        text("F", 70_000, "=fields.a_very_long_name_that_cannot_fit_in_the_space_there_is_for_it"),
    ]));
    let texts = outline(&report);
    let expected = ["[who]", "[unit price, note]", "[n]", "[count]", "2", "for some rows"];
    assert_eq!(texts[0][..6], expected);
    assert_eq!(texts[0].len(), 7);
    assert!(texts[0][6].ends_with('…'), "{texts:?}");
}

#[test]
fn stand_ins_for_numbers_are_on_the_right() {
    let cases = [
        ("=sum(fields.n) / 100", "", true),
        ("=fields.n", "N2", true),
        ("=fields.n", "#,##0", true),
        ("=fields.n", "", false),
        ("=fields.due", "dd MMM yyyy", false),
        ("=`${fields.n}: ${count()} orders`", "", false),
    ];
    for (text, format, right) in cases {
        let report = report(json!([{"name": "T", "type": "text", "x": 0, "y": 0, "width": 90000,
            "height": 5000, "text": text, "format": format}]));
        let fonts = Fonts::bundled();
        let (list, warnings) =
            reporter_engine::outline_layout(&report, input(&json!({}), &fonts)).unwrap();
        let left = Out { list, warnings }.prims(0).iter().find_map(|p| match p {
            Prim::Text { text, line, .. } => Some(text.lines[*line].runs[0].x),
            _ => None,
        });
        assert_eq!(left.unwrap() > 0.0, right, "{text} {format}");
    }
}
