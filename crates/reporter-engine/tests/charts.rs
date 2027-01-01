//! What charts draw. The body is 100 mm by 100 mm throughout.

mod common;

use common::{Out, layout, report, rows, try_layout};
use reporter_engine::RenderError;
use reporter_engine::display::{Color, Prim, Rect};
use serde_json::{Value as Json, json};

const BLUE: Color = Color([0x31, 0x42, 0xc4]);
const ORANGE: Color = Color([0xf0, 0x48, 0x0f]);
const GREY: Color = Color([0x8a, 0x90, 0xa3]);

fn chart(changes: Json) -> Json {
    let mut chart = json!({"type": "chart", "name": "C", "x": 0, "y": 0, "width": 100000,
        "height": 60000, "dataset": "D", "form": "column", "category": "fields.k",
        "values": [{"value": "sum(fields.n)"}], "show_values": true});
    let all = chart.as_object_mut().unwrap();
    all.extend(changes.as_object().unwrap().clone());
    chart
}

fn draw(changes: Json, data: &[(&str, i64)]) -> Out {
    layout(&report(json!([chart(changes)])), &rows(data))
}

/// Shapes larger than a swatch in one colour, in drawing order.
fn marks(out: &Out, page: usize, wanted: Color) -> Vec<Rect> {
    let mark = |prim: Prim| match prim {
        Prim::Fill { rect, color } if color == wanted => Some(rect),
        Prim::Path { rect, path } if path.fill == Some(wanted) => Some(rect),
        _ => None,
    };
    let large = |r: &Rect| r.width.0.max(r.height.0) > 2500;
    out.prims(page).into_iter().filter_map(mark).filter(large).collect()
}

fn has(out: &Out, text: &str) -> bool {
    out.position(text).is_some()
}

#[test]
fn columns_stand_on_zero_and_match_their_values() {
    let out = draw(json!({}), &[("a", 40), ("b", 10), ("a", 40), ("c", -20)]);
    let bars = marks(&out, 0, BLUE);
    let [a, b, c] = bars[..] else { panic!("{bars:?}") };
    assert!((a.height.0 - b.height.0 * 8).abs() <= 8, "{} {}", a.height.0, b.height.0);
    assert_eq!(a.bottom(), b.bottom());
    assert!((c.y.0 - a.bottom().0).abs() <= 1, "a negative column hangs from zero");
    assert!((c.height.0 - b.height.0 * 2).abs() <= 2);
    for text in ["80", "10", "-20", "a", "b", "c", "0", "60"] {
        assert!(has(&out, text), "{text}: {:?}", out.texts());
    }
    assert_eq!(out.warnings, []);
}

#[test]
fn a_chart_moves_whole_to_the_next_page() {
    let mut items = json!([chart(json!({"y": 50000})), chart(json!({"name": "First"}))]);
    items[1]["height"] = 45000.into();
    let out = layout(&report(items), &rows(&[("a", 1)]));
    assert_eq!(out.list.pages.len(), 2);
    assert_eq!((marks(&out, 0, BLUE).len(), marks(&out, 1, BLUE).len()), (1, 1));

    // Also from inside a rectangle that is taller than a page and has to be cut.
    let inner = [chart(json!({"y": 60000})), chart(json!({"name": "First"}))];
    let frame = json!({"type": "rectangle", "name": "R", "x": 0, "y": 0, "width": 100000,
                       "height": 120000, "background": "#eeeeee", "items": inner});
    let out = layout(&report(json!([frame])), &rows(&[("a", 1)]));
    assert_eq!((marks(&out, 0, BLUE).len(), marks(&out, 1, BLUE).len()), (1, 1));
}

fn per_group(chart: Json) -> Json {
    let content = json!({"type": "rectangle", "items": [chart]});
    json!([{"type": "tablix", "name": "T", "x": 0, "y": 0, "width": 100000, "height": 60000,
            "dataset": "D", "columns": [100000],
            "rows": [{"height": 60000, "cells": [{"content": content}]}],
            "row_groups": [{"group": {"name": "Sign", "by": ["fields.n > 100"]}}]}])
}

#[test]
fn a_chart_in_a_group_covers_that_group() {
    let data = rows(&[("a", 1), ("b", 2), ("b", 200), ("a", 3)]);
    let out = layout(&report(per_group(chart(json!({})))), &data);
    let texts = out.texts();
    assert!(texts[0].contains(&"4".into()) && !texts[0].contains(&"200".into()), "{texts:?}");
    assert!(texts[1].contains(&"200".into()) && !texts[1].contains(&"a".into()), "{texts:?}");
}

#[test]
fn shares_of_a_named_group_are_right() {
    // The group around the chart has the name the engine might use for a category.
    let mut items = per_group(chart(
        json!({"values": [{"value": "sum(fields.n) / sum(fields.n, \"Category\")"}]}),
    ));
    items[0]["row_groups"][0]["group"]["name"] = "Category".into();
    let out = layout(&report(items), &rows(&[("a", 1), ("b", 3), ("b", 200)]));
    let texts = out.texts();
    assert!(texts[0].contains(&"0.25".into()) && texts[0].contains(&"0.75".into()), "{texts:?}");

    // The dataset's name means the same in a chart as in a text box beside it.
    let share = json!({"values": [{"value": "sum(fields.n) / sum(fields.n, \"D\")"}]});
    let out = layout(&report(per_group(chart(share))), &rows(&[("a", 100), ("b", 300)]));
    let texts = out.texts();
    assert!(texts[0].contains(&"0.25".into()), "{texts:?}");
    assert!(texts[1].contains(&"0.75".into()), "{texts:?}");
}

#[test]
fn other_is_chosen_by_share_too() {
    let data: Vec<_> =
        ["a", "b", "c", "d", "e", "f", "g"].into_iter().zip([1, 9, 9, 9, 9, 9, 9]).collect();
    let share = json!([{"value": "sum(fields.n) / sum(fields.n, \"D\")"}]);
    let out = draw(json!({"form": "pie", "values": share, "show_values": false}), &data);
    assert!(!has(&out, "a") && has(&out, "g"), "the smallest has to go: {:?}", out.texts());
}

#[test]
fn a_series_keeps_its_colour_in_every_group() {
    let split = json!({"category": "1", "series": "fields.k"});
    let data = rows(&[("a", 1), ("b", 2), ("b", 200)]);
    let out = layout(&report(per_group(chart(split))), &data);
    assert_eq!((marks(&out, 0, BLUE).len(), marks(&out, 0, ORANGE).len()), (1, 1));
    // The second group has no "a", and "b" stays orange.
    assert_eq!((marks(&out, 1, BLUE).len(), marks(&out, 1, ORANGE).len()), (0, 1));
}

#[test]
fn charts_of_the_same_field_use_the_same_colours() {
    let sort = json!([{"by": "sum(fields.n)", "descending": true}]);
    let pie = chart(json!({"form": "pie", "sort": sort, "height": 45000}));
    let split = json!({"name": "S", "category": "1", "series": "fields.k", "y": 50000,
                       "height": 45000});
    let out = layout(&report(json!([pie, chart(split)])), &rows(&[("a", 1), ("b", 9)]));
    // "b" is the first slice because it is the largest, but the second name.
    let [slice, column] = marks(&out, 0, ORANGE)[..] else { panic!() };
    assert!(slice.width == slice.height && column.height.0 > marks(&out, 0, BLUE)[1].height.0);
}

#[test]
fn filter_and_sort_apply() {
    let sort = json!([{"by": "sum(fields.n)", "descending": true}]);
    let options = json!({"filter": "fields.n < 50", "sort": sort});
    let out = draw(options, &[("a", 5), ("b", 20), ("c", 99), ("d", 10)]);
    let heights: Vec<_> = marks(&out, 0, BLUE).iter().map(|r| r.height).collect();
    assert_eq!(heights.len(), 3);
    assert!(heights.is_sorted_by(|a, b| a > b));
    assert!(!has(&out, "c"));
}

#[test]
fn what_has_no_colour_left_becomes_other() {
    let letters = ["a", "b", "c", "d", "e", "f", "g", "h", "i"];
    let mut data: Vec<_> = letters.iter().zip(1..).map(|(k, i)| (*k, i * 10)).collect();
    data.push(("a", 40));
    let options = json!({"category": "1", "series": "fields.k", "other_label": "Rest",
                         "values": [{"value": "avg(fields.n)"}]});
    let out = draw(options, &data);
    // The two smallest averages, 20 and 25, belong to "b" and "a". Averaged over their three
    // rows that is 23.33, not the sum or the average of the two.
    assert!(has(&out, "23.33") && has(&out, "Rest"), "{:?}", out.texts());
    assert!(!has(&out, "a") && !has(&out, "b") && has(&out, "c"));
    assert_eq!(marks(&out, 0, GREY).len(), 1);
}

#[test]
fn lines_have_gaps_where_there_is_no_data() {
    let data = [("a", 1), ("a", 2), ("a", 3), ("b", 1), ("a", 5), ("a", 6), ("a", 8)];
    let options = json!({"form": "line", "category": "fields.n", "series": "fields.k",
                         "values": [{"value": "count()"}], "show_values": false});
    let out = draw(options, &data);
    let lines: Vec<_> = out
        .prims(0)
        .into_iter()
        .filter_map(|p| match p {
            Prim::Path { path, .. } if path.fill.is_none() => Some(path.steps.len()),
            _ => None,
        })
        .collect();
    assert_eq!(lines, [6], "without a gap the line runs through");

    let options = json!({"form": "line", "category": "fields.k", "show_values": false,
                         "values": [{"value": "if fields.k == \"c\" { () } else { 1 }"}]});
    let out = draw(options, &[("a", 1), ("b", 1), ("c", 1), ("d", 1)]);
    let mut lines = 0;
    for prim in out.prims(0) {
        lines += usize::from(matches!(prim, Prim::Path { path, .. } if path.fill.is_none()));
    }
    // One line from a to b, and a lone dot for d.
    assert_eq!(lines, 1);
    assert_eq!(out.warnings, []);
}

#[test]
fn pies_show_shares_and_leave_out_negatives() {
    let out = draw(json!({"form": "pie"}), &[("a", 75), ("b", 25), ("c", -10)]);
    for text in ["75%", "25%", "a: 75", "b: 25"] {
        assert!(has(&out, text), "{text}: {:?}", out.texts());
    }
    assert_eq!(out.warnings.len(), 1);
    assert!(out.warnings[0].message.contains("negative"));

    let thin = draw(json!({"form": "pie", "show_values": false}), &[("a", 990), ("b", 10)]);
    assert!(has(&thin, "b (1.0%)"), "{:?}", thin.texts());
}

/// The categories the designer writes for dates, with one date left blank.
#[test]
fn dates_by_period() {
    let columns = json!([{"name": "k", "type": "date"}, {"name": "n", "type": "integer"}]);
    let days = json!([["2026-02-20", 1], ["2026-01-05", 2], ["2026-02-03", 3], [null, 4]]);
    let data = json!({"D": {"columns": columns, "rows": days}});
    for (category, format, expected) in [
        ("fields.k", "d", ["–", "01/05/2026", "02/03/2026", "02/20/2026"].as_slice()),
        ("start_of_month(fields.k)", "MMM yyyy", &["–", "Jan 2026", "Feb 2026"]),
        ("`${fields.k.year} Q${fields.k.quarter}`", "", &["Q", "2026 Q1"]),
        ("fields.k.year", "", &["–", "2026"]),
    ] {
        let sort = json!([{"by": category}]);
        let options = json!({"category": category, "category_format": format, "sort": sort});
        let out = layout(&report(json!([chart(options)])), &data);
        assert_eq!(out.warnings, [], "{category}");
        let texts = &out.texts()[0];
        assert!(expected.iter().all(|e| texts.contains(&(*e).to_owned())), "{texts:?}");
    }
}

#[test]
fn nothing_to_draw() {
    let options = json!({"title": "Sales", "no_rows_text": "No sales"});
    let out = draw(options, &[]);
    assert_eq!(out.texts(), [["Sales", "No sales"]]);
    assert_eq!(draw(json!({"title": "=`T${1 + 1}`"}), &[]).texts(), [["T2"]]);
}

#[test]
fn odd_values_warn_instead_of_failing() {
    let text = draw(json!({"values": [{"value": "fields.k"}]}), &[("a", 1)]);
    assert!(text.warnings[0].message.contains("text"), "{:?}", text.warnings);
    let small = draw(json!({"width": 8000, "height": 8000}), &[("a", 1)]);
    assert!(small.warnings[0].message.contains("room"), "{:?}", small.warnings);
    for form in ["column", "bar", "line", "pie"] {
        let huge = [("a", i64::MAX), ("b", i64::MIN), ("a", 0)];
        draw(json!({"form": form, "stacked": true}), &huge);
        let many: Vec<_> = (0..3000).map(|n| ("a", n)).collect();
        let options = json!({"form": form, "category": "fields.n", "category_format": "N0"});
        let out = draw(options, &many);
        assert_eq!(out.warnings.is_empty(), form == "pie", "{form}");
    }
}

#[test]
fn mistakes_are_found_before_rendering() {
    let message = |items: Json| match try_layout(&report(items), &rows(&[])) {
        Err(RenderError::Invalid(problems)) => problems[0].message.clone(),
        other => panic!("{:?}", other.map(|_| ())),
    };
    let two = json!([{"value": "1"}, {"value": "2"}]);
    for (changes, expected) in [
        (json!({"dataset": "X"}), "no dataset"),
        (json!({"values": []}), "needs a value"),
        (json!({"values": two, "series": "fields.k"}), "several values"),
        (json!({"values": two, "form": "pie"}), "one value"),
        (json!({"colors": ["nope"]}), "not a colour"),
        (json!({"category": "fields."}), ""),
    ] {
        let message = message(json!([chart(changes)]));
        assert!(message.contains(expected), "{message}");
    }

    let mut direct = per_group(json!({}));
    direct[0]["rows"][0]["cells"][0]["content"] = chart(json!({}));
    let content = direct[0]["rows"][0]["cells"][0]["content"].as_object_mut().unwrap();
    for key in ["name", "x", "y", "width", "height"] {
        content.remove(key);
    }
    assert!(message(direct).contains("rectangle"));

    let mut header = report(json!([]));
    header.page_header =
        serde_json::from_value(json!({"height": 9, "items": [chart(json!({}))]})).unwrap();
    let Err(RenderError::Invalid(problems)) = try_layout(&header, &rows(&[])) else { panic!() };
    assert!(problems[0].message.contains("header"));
}

#[test]
fn only_the_largest_categories() {
    let data = [("a", 40), ("b", 10), ("a", 40), ("c", 20), ("d", 10)];
    let top = |count: i64, smallest: bool| json!({"by": "sum(fields.n)", "count": count, "smallest": smallest});
    let shown = |changes: Json| {
        let out = draw(changes, &data);
        assert_eq!(out.warnings, []);
        // A pie writes a name and its number together.
        let named = |name: &str| has(&out, name) || has(&out, &format!("{name}: 10"));
        ["a", "b", "c", "d", "Other"].into_iter().filter(|n| named(n)).collect::<String>()
    };
    assert_eq!(shown(json!({"top": top(2, false)})), "ac");
    assert_eq!(shown(json!({"category_filter": "sum(fields.n) < 30"})), "bcd");
    assert_eq!(shown(json!({"category_filter": "count() > 9", "no_rows_text": "b"})), "b");
    // The slices left out are not "Other" either.
    for form in ["pie", "bar", "line"] {
        assert_eq!(shown(json!({"form": form, "legend": "right", "top": top(1, true)})), "bd");
    }
    assert_eq!(shown(json!({"series": "fields.k", "top": top(1, false)})), "a");
}
