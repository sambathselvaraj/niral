//! The pages of a report before there is any data.

mod common;

use common::{Out, fixture, input, report};
use reporter_engine::display::Prim;
use reporter_engine::text::Fonts;
use reporter_engine::{ParamValue, model::Report, value::Value};
use serde_json::json;
use std::path::Path;

fn outline(report: &Report) -> Vec<Vec<String>> {
    let fonts = Fonts::bundled();
    let (list, warnings) =
        reporter_engine::outline_layout(report, input(&json!({}), &fonts)).unwrap();
    Out { list, warnings }.texts()
}

fn scripted(layout: &str) -> Report {
    let source = format!(
        "report.add_parameter(#{{ name: \"from\", label: \"From\", type: \"date\", required: true }});
        report.add_dataset(#{{ name: \"Lines\" }});
        fn layout(report, params, data) {{\n{layout}\n}}"
    );
    let run_at = "2026-03-05T09:30:00Z".parse().unwrap();
    reporter_engine::declare(&source, "Test", run_at, &Default::default()).unwrap()
}

#[test]
fn every_sample_has_one() {
    for name in ["invoice", "charts", "grouped", "matrix"] {
        let (mut report, _) = fixture(name);
        let fonts = Fonts::bundled();
        let pdf = reporter_engine::outline(&report, input(&json!({}), &fonts)).unwrap();
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR"));
        std::fs::write(folder.join(format!("outline-{name}.pdf")), pdf.pdf).unwrap();
        let texts = outline(&report);
        let all = texts.concat().join("\n");
        assert!(all.contains('[') && !all.contains("#Error"), "{name}: {all}");
        assert!(!all.contains("fields") && !all.contains("sum("), "{name}: {all}");

        // Its script makes the same pages.
        let source = reporter_engine::script::write(&report);
        let run_at = input(&json!({}), &fonts).run_at;
        report =
            reporter_engine::declare(&source, &report.name, run_at, &Default::default()).unwrap();
        assert_eq!(outline(&report), texts, "{name}");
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

#[test]
fn scripts_work_with_stand_ins() {
    let texts = outline(&scripted(
        r##"
        let y = 0;
        let show = |value| { report.body.add(#{ type: "text", y: y, width: mm(150), height: mm(5), text: value }); y += mm(6); };
        for who in data.Lines.distinct("who") {
            let total = 0;
            for line in data.Lines.matching("who", who) { total += line.n * 2 - 1; }
            show.call(who);
            show.call(total);
            show.call(`${who} has ${total / 3} from ${format(params.from, "dd MMM")}`);
            show.call(expr("format(" + quoted(total) + ", \"N2\")"));
        }
        let line = data.Lines[0];
        show.call(format(line.price, "C2") + " " + format(round(line.price, 1), "N1"));
        show.call(line.due.year);
        show.call(if line.n > 5 || line.n == 0 { "many" } else { "few" });
        while line.n > 0 { }
        let sorted = [line.n, line.price];
        sorted.sort(|a, b| if a > b { 1 } else if a < b { -1 } else { 0 });
        show.call("first " + sorted[0]);
        "##,
    ));
    let expected = [
        "[who]",
        "[n]",
        "[who] has [n] from [From]",
        // A formula made with a stand-in need not work.
        "[…]",
        "[price] [price]",
        "[due]",
        "few",
        "first [n]",
    ];
    assert_eq!(texts, [expected]);
}

#[test]
fn keeps_the_values_that_are_known() {
    let report = scripted(
        "report.body.add(#{ type: \"text\", width: mm(90), height: mm(5), text: format(params.from, \"yyyy\") });",
    );
    let fonts = Fonts::bundled();
    let mut input = input(&json!({}), &fonts);
    let date = "2026-01-31".parse().unwrap();
    input.params.insert("from".into(), ParamValue::One(Value::Date(date)));
    let (list, warnings) = reporter_engine::outline_layout(&report, input).unwrap();
    assert_eq!(Out { list, warnings }.texts(), [["2026"]]);
}

#[test]
fn what_cannot_be_shown_without_data_is_an_error() {
    // Ends with a number, but not with a stand-in.
    let endless = scripted("let n = data.Lines[0].n; while n != 0 { n -= 1; }");
    let fonts = Fonts::bundled();
    let mut limited = input(&json!({}), &fonts);
    let soon = std::time::Instant::now() + std::time::Duration::from_millis(100);
    limited.control = std::sync::Arc::new(reporter_engine::Control::with_deadline(soon));
    assert!(matches!(
        reporter_engine::outline(&endless, limited),
        Err(reporter_engine::RenderError::Stopped(_))
    ));

    let report = scripted("if data.Lines[0].paid { report.body.height = 0; }");
    assert!(reporter_engine::outline(&report, input(&json!({}), &fonts)).is_err());
}
