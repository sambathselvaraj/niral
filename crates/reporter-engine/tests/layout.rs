//! One test per layout rule. The body is 100 mm by 100 mm throughout.

mod common;

use common::{content, layout, report, rows, try_layout};
use reporter_engine::display::Prim;
use reporter_engine::model::Report;
use reporter_engine::{Control, RenderError, Stop};
use serde_json::{Value as Json, json};
use std::sync::Arc;

fn text(name: &str, y: i64, height: i64, text: &str) -> Json {
    json!({"type": "text", "name": name, "x": 0, "y": y, "width": 50000, "height": height,
           "text": text, "style": {"padding": 0}})
}

fn cell(text: &str) -> Json {
    json!({"content": {"type": "text", "text": text, "style": {"padding": 0}}})
}

/// A one-column table with 10 mm rows, `y` below the top.
fn table(y: i64, cells: &[&str], row_groups: Json) -> Json {
    let rows: Vec<_> = cells.iter().map(|c| json!({"height": 10000, "cells": [cell(c)]})).collect();
    json!({"type": "tablix", "name": "T", "x": 0, "y": y, "width": 50000, "height": 10000,
           "dataset": "D", "columns": [50000], "rows": rows, "row_groups": row_groups})
}

fn detail() -> Json {
    json!({"group": {"name": "Row"}})
}

fn numbered(count: i64) -> Json {
    rows(&(1..=count).map(|n| ("a", n)).collect::<Vec<_>>())
}

const LONG: &str = "This sentence is long enough that it has to wrap over several lines when the \
box is only fifty millimetres wide, which makes the box grow.";

#[test]
fn growing_text_pushes_down_only_what_is_below() {
    let mut beside = text("Beside", 0, 5000, "beside");
    beside["x"] = 60000.into();
    let out = layout(
        &report(json!([text("A", 0, 5000, LONG), beside, text("B", 8000, 5000, "below")])),
        &rows(&[]),
    );
    let lines = out.texts()[0].len() as i64 - 2;
    assert!(lines >= 3, "{lines}");
    let line_height = out.list.pages[0].prims[0].rect().height.0;
    assert_eq!(out.find("beside"), (0, 0));
    // The designed gap of 3 mm is kept.
    assert_eq!(out.find("below"), (0, lines * line_height + 3000));
}

#[test]
fn table_pushes_following_items_onto_the_next_page() {
    let items =
        json!([table(0, &["=fields.n"], json!([detail()])), text("After", 15000, 5000, "after")]);
    let out = layout(&report(items.clone()), &numbered(12));
    assert_eq!(out.find("10"), (0, 90000));
    assert_eq!(out.find("11"), (1, 0));
    assert_eq!(out.find("after"), (1, 25000));
    // With fewer rows than designed for, nothing moves up.
    assert_eq!(layout(&report(items), &numbered(1)).find("after"), (0, 15000));
}

#[test]
fn repeated_rows_and_group_headers() {
    let groups = json!([
        {"repeat": true},
        {"group": {"name": "K", "by": ["fields.k"]}, "children": [{"repeat": true}, detail(), {}]},
        {}
    ]);
    let cells = ["Heading", "=`Group ${fields.k}`", "=fields.n", "=`Sum ${sum(fields.n)}`", "End"];
    let data = rows(&[("a", 1), ("b", 2), ("a", 3), ("b", 4), ("b", 5), ("b", 6), ("b", 7)]);
    let out = layout(&report(json!([table(0, &cells, groups)])), &data);
    assert_eq!(
        out.texts(),
        [
            vec!["Heading", "Group a", "1", "3", "Sum 4", "Group b", "2", "4", "5", "6"],
            vec!["Heading", "Group b", "7", "Sum 24", "End"],
        ]
    );
}

#[test]
fn a_heading_is_not_stranded_at_the_bottom() {
    let groups = json!([{"group": {"name": "K", "by": ["fields.k"]}, "children": [{}, detail()]}]);
    let cells = ["=`Group ${fields.k}`", "=fields.n"];
    let mut data: Vec<_> = (1..=8).map(|n| ("a", n)).collect();
    data.push(("b", 9));
    // Group a fills 9 of 10 rows, so the heading of b would fit but its first row would not.
    let out = layout(&report(json!([table(0, &cells, groups)])), &rows(&data));
    assert_eq!(out.find("8"), (0, 80000));
    assert_eq!(out.find("Group b"), (1, 0));
}

#[test]
fn keep_together_and_page_breaks() {
    let cells = ["=fields.n"];
    let data: Vec<_> = (1..=7).map(|n| ("a", n)).chain((8..=12).map(|n| ("b", n))).collect();
    let render = |options: Json| {
        let mut group = json!({"group": {"name": "K", "by": ["fields.k"]}, "children": [detail()]});
        for (key, value) in options.as_object().unwrap() {
            group[key] = value.clone();
        }
        let mut report =
            report(json!([table(0, &cells, json!([group])), text("After", 10000, 5000, "after")]));
        report.body.height = Default::default();
        layout(&report, &rows(&data))
    };
    assert_eq!(render(json!({})).find("8"), (0, 70000));
    assert_eq!(render(json!({"keep_together": true})).find("8"), (1, 0));

    let between = render(json!({"page_break": "between"}));
    assert_eq!((between.find("1"), between.find("8")), ((0, 0), (1, 0)));
    assert_eq!(between.list.pages.len(), 2);
    // Neither kind leaves a blank page at the start or the end.
    assert_eq!(render(json!({"page_break": "before"})).list.pages.len(), 2);
    let after = render(json!({"page_break": "after"}));
    assert_eq!((after.find("8"), after.list.pages.len()), ((1, 0), 2));
}

#[test]
fn a_group_too_big_for_a_page_is_split_even_if_kept_together() {
    let group = json!([{"group": {"name": "K", "by": ["fields.k"]}, "keep_together": true,
                        "children": [detail()]}]);
    let items = json!([text("Top", 0, 20000, "top"), table(20000, &["=fields.n"], group)]);
    let out = layout(&report(items), &numbered(15));
    assert_eq!(out.find("1"), (0, 20000));
    assert_eq!(out.list.pages.len(), 2);
}

#[test]
fn a_row_taller_than_a_page_splits_between_lines() {
    let long = LONG.repeat(20);
    let out = layout(&report(json!([table(0, &[&long], json!([{}]))])), &rows(&[]));
    assert!(out.list.pages.len() > 1);
    let shown: usize = out.texts().iter().map(Vec::len).sum();
    let words = out.texts().concat().join(" ");
    assert_eq!(words.split_whitespace().count(), long.split_whitespace().count());
    assert!(shown > 30);
    for prim in out.list.pages.iter().flat_map(|p| &p.prims) {
        assert!(prim.rect().bottom().0 <= 110_000, "a line crosses the page end");
    }
}

#[test]
fn a_text_box_taller_than_a_page_splits_too() {
    let long = LONG.repeat(20);
    let out = layout(&report(json!([text("A", 0, 5000, &long)])), &rows(&[]));
    let words = out.texts().concat().join(" ");
    assert_eq!(words.split_whitespace().count(), long.split_whitespace().count());
    assert!(out.list.pages.len() > 1);
}

fn matrix(extra: Json) -> Json {
    let mut item = json!({
        "type": "tablix", "name": "M", "x": 0, "y": 0, "width": 50000, "height": 10000,
        "dataset": "D", "columns": [30000], "rows": [{"height": 10000, "cells": [cell("=sum(fields.n)")]}],
        "row_header_widths": [20000], "column_header_heights": [10000], "corner": cell("corner"),
        "row_groups": [{"group": {"name": "R", "by": ["fields.k"]}, "header": cell("=`row ${fields.k}`")}],
        "column_groups": [{"group": {"name": "C", "by": ["fields.n % 4"], "sort": [{"by": "fields.n % 4"}]},
                           "header": cell("=`col ${fields.n % 4}`")}]
    });
    for (key, value) in extra.as_object().unwrap() {
        item[key] = value.clone();
    }
    json!([item])
}

#[test]
fn matrix_columns_spill_sideways_with_row_headers() {
    let data = rows(&[("a", 1), ("a", 2), ("b", 3), ("b", 4), ("a", 5)]);
    let out = layout(&report(matrix(json!({}))), &data);
    // Two 30 mm columns fit beside the 20 mm header. A combination without rows is blank.
    assert_eq!(
        out.texts(),
        [
            vec!["col 0", "col 1", "corner", "6", "row a", "4", "row b"],
            vec!["col 2", "col 3", "corner", "2", "row a", "3", "row b"],
        ]
    );
}

#[test]
fn matrix_scopes() {
    let data = rows(&[("a", 1), ("a", 2), ("b", 5)]);
    let share = cell(
        "=`${sum(fields.n)}/${sum(fields.n, \"R\")}/${sum(fields.n, \"C\")}/${sum(fields.n, \"D\")}`",
    );
    let out =
        layout(&report(matrix(json!({"rows": [{"height": 10000, "cells": [share]}]}))), &data);
    // Row a: column 1 holds 1 of the row's 3, of the column's 6, of all 8.
    assert!(out.texts()[0].contains(&"1/3/6/8".to_owned()), "{:?}", out.texts());
    assert!(out.texts()[0].contains(&"5/5/6/8".to_owned()));
}

#[test]
fn row_group_headers_repeat_beside_their_rows() {
    let mut item = table(
        0,
        &["=fields.n"],
        json!([
            {"group": {"name": "K", "by": ["fields.k"]}, "header": cell("=`K ${fields.k}`"), "children": [detail()]}
        ]),
    );
    item["row_header_widths"] = json!([20000]);
    let out = layout(&report(json!([item])), &numbered(12));
    assert_eq!(out.texts()[1], ["11", "12", "K a"]);
    assert!(out.texts()[0].contains(&"K a".to_owned()));
}

#[test]
fn rows_with_a_header_of_their_own_repeat() {
    let inner =
        json!({"group": {"name": "N", "by": ["fields.n"]}, "header": cell("=`N ${fields.n}`")});
    let mut item = table(
        0,
        &["Value", "=fields.n * 10"],
        json!([
            // A title for each column of group headers.
            {"header": cell("Key"), "repeat": true, "children": [{"header": cell("Number")}]},
            {"group": {"name": "K", "by": ["fields.k"]}, "header": cell("=`K ${fields.k}`"),
             "children": [inner]}
        ]),
    );
    item["row_header_widths"] = json!([20000, 20000]);
    let out = layout(&report(json!([item])), &numbered(12));
    let texts = out.texts();
    let page = |n: usize| &texts[n];
    for n in [0, 1] {
        assert_eq!(page(n)[..3], ["Value", "Number", "Key"], "page {n}");
    }
    assert_eq!(page(1)[3..], ["100", "N 10", "110", "N 11", "120", "N 12", "K a"]);
    assert_eq!(out.list.pages.len(), 2);
}

#[test]
fn a_heading_with_a_header_is_not_stranded() {
    let mut item = table(
        0,
        &["Value", "=fields.n"],
        json!([{"header": cell("Key"), "children": [{}]}, {"group": {"name": "Each"}, "header": cell("k")}]),
    );
    item["row_header_widths"] = json!([20000]);
    item["y"] = json!(85000);
    // The heading would fit under what is above, but its first row would not.
    let out = layout(&report(json!([text("Top", 0, 80000, "top"), item])), &numbered(2));
    assert_eq!(out.find("Key").0, 1);
}

#[test]
fn spans_filters_sorting_and_visibility() {
    let mut item = table(
        0,
        &["x"],
        json!([
            {},
            {"group": {"name": "Row", "sort": [{"by": "fields.n", "descending": true}]}},
            {"visible": "=count() > 99"}
        ]),
    );
    let wide = json!({"col_span": 2, "content": cell("wide")["content"]});
    item["columns"] = json!([20000, 20000]);
    item["filter"] = "fields.n > 1".into();
    item["rows"] = json!([
        {"height": 10000, "cells": [wide, {}]},
        {"height": 10000, "cells": [cell("=fields.n"), cell("=running_sum(fields.n)")]},
        {"height": 10000, "cells": [cell("hidden"), {}]}
    ]);
    let out = layout(&report(json!([item])), &numbered(3));
    assert_eq!(out.texts()[0], ["wide", "3", "3", "2", "5"]);
    assert_eq!(out.list.pages[0].prims[0].rect().width.0, 40000);
}

/// Groups by `k`, and below them a total of everything.
fn customers(group: Json) -> Json {
    let mut by_customer = json!({"name": "G", "by": ["fields.k"]});
    by_customer.as_object_mut().unwrap().extend(group.as_object().unwrap().clone());
    table(
        0,
        &[
            "=`${fields.k} ${sum(fields.n)} ${running_sum(sum(fields.n, \"G\"), \"D\")}`",
            "=sum(fields.n)",
        ],
        json!([{"group": by_customer}, {}]),
    )
}

#[test]
fn groups_with_a_filter_or_only_the_largest() {
    let data = rows(&[("a", 5), ("b", 7), ("c", 1), ("a", 5), ("d", 7), ("e", 2)]);
    let shown = |group: Json| {
        let out = layout(&report(json!([customers(group)])), &data);
        assert_eq!(out.warnings, []);
        let mut texts = out.texts()[0].clone();
        // What a filter leaves out still counts.
        assert_eq!(texts.pop().unwrap(), "27");
        texts.iter().map(|t| t[..1].to_owned()).collect::<String>()
    };
    let top = |count: Json, more: Json| {
        let mut top = json!({"by": "sum(fields.n)", "count": count});
        top.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        json!({"top": top})
    };
    assert_eq!(shown(json!({"filter": "sum(fields.n) > 2"})), "abd");
    assert_eq!(shown(top(json!(1), json!({}))), "a");
    // Equal ones stay together.
    assert_eq!(shown(top(json!(2), json!({}))), "abd");
    assert_eq!(shown(top(json!("=1 + 1"), json!({"smallest": true}))), "ce");
    // A share of five groups: up for the largest, down for the smallest.
    assert_eq!(shown(top(json!(25), json!({"percent": true, "smallest": true}))), "c");
    assert_eq!(shown(top(json!(75), json!({"percent": true}))), "abde");
    assert_eq!(shown(top(json!(99), json!({}))), "abcde");
    assert_eq!(shown(top(json!(0), json!({}))), "");
    // First the filter, then the largest of what is left. The order stays.
    let mut both = top(json!(1), json!({}));
    both["filter"] = "fields.k != \"a\"".into();
    both["sort"] = json!([{"by": "fields.k", "descending": true}]);
    assert_eq!(shown(both), "db");
}

#[test]
fn running_totals_leave_out_dropped_groups() {
    let mut item = table(
        0,
        &["=`${fields.n}: ${row_number(\"D\")}, ${running_sum(fields.n, \"D\")}`"],
        json!([{"group": {"name": "Row", "filter": "fields.n % 2 == 0"}}]),
    );
    let out = layout(&report(json!([item.clone()])), &numbered(5));
    assert_eq!(out.texts()[0], ["2: 1, 2", "4: 2, 6"]);

    // On the table instead, the others do not count at all.
    item = table(0, &["=fields.n", "=sum(fields.n)"], json!([detail(), {}]));
    item["top"] = json!({"by": "fields.n", "count": 2});
    let out = layout(&report(json!([item])), &numbered(5));
    assert_eq!(out.texts()[0], ["4", "5", "9"]);
}

#[test]
fn matrix_columns_can_be_left_out() {
    let data = rows(&[("a", 1), ("a", 2), ("b", 3), ("b", 6)]);
    let mut items = matrix(json!({}));
    items[0]["column_groups"][0]["group"]["top"] = json!({"by": "sum(fields.n)", "count": 1});
    let out = layout(&report(items), &data);
    assert_eq!(out.texts()[0], ["col 2", "corner", "2", "row a", "6", "row b"]);
}

#[test]
fn how_many_must_be_a_number() {
    let broken = customers(json!({"top": {"by": "sum(fields.n)", "count": -1}}));
    let error = try_layout(&report(json!([broken])), &numbered(1));
    let Err(RenderError::Invalid(problems)) = error else { panic!("{error:?}") };
    assert!(problems[0].message.contains("cannot be negative"), "{problems:?}");
    let unclear = customers(json!({"top": {"by": "sum(fields.n)", "count": "=\"x\""}}));
    let out = layout(&report(json!([unclear])), &numbered(1));
    assert_eq!(out.texts()[0], ["1"]);
    assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
}

#[test]
fn empty_datasets() {
    let mut item =
        table(0, &["Heading", "=fields.n", "=`${count()} rows`"], json!([{}, detail(), {}]));
    assert_eq!(layout(&report(json!([item])), &rows(&[])).texts()[0], ["Heading", "0 rows"]);
    item["no_rows_text"] = "Nothing sold".into();
    assert_eq!(layout(&report(json!([item])), &rows(&[])).texts()[0], ["Nothing sold"]);
}

#[test]
fn rectangles_grow_around_tables() {
    let rectangle = json!([{
        "type": "rectangle", "name": "Box", "x": 0, "y": 5000, "width": 60000, "height": 20000,
        "background": "#eeeeee", "border": {"bottom": {"width": 200}},
        "items": [table(5000, &["=fields.n"], json!([detail()]))]
    }]);
    let out = layout(&report(rectangle), &numbered(12));
    assert_eq!(out.find("1"), (0, 10000));
    let fills = |page: usize| -> Vec<(i64, i64)> {
        let prims = out.list.pages[page].prims.iter();
        prims
            .filter(|p| matches!(p, Prim::Fill { .. }))
            .map(|p| (p.rect().y.0 - 10_000, p.rect().height.0))
            .collect()
    };
    // The background covers the rest of page 1 and the used part of page 2, where the
    // bottom border is.
    assert_eq!(fills(0), [(5000, 95000)]);
    assert_eq!(fills(1), [(0, 30000), (29900, 200)]);
}

#[test]
fn page_numbers_and_sections() {
    let mut r = report(json!([table(0, &["=fields.n"], json!([detail()]))]));
    let footer = json!({"height": 10000, "items": [text("F", 0, 5000, "=`${globals.page}/${globals.total_pages}`")]});
    r.page_footer = serde_json::from_value(footer).unwrap();
    let out = layout(&r, &numbered(10));
    assert_eq!(out.find("1/2"), (0, 90000));
    assert_eq!(out.find("2/2"), (1, 90000));
    assert_eq!(out.find("10"), (1, 0));
}

#[test]
fn a_failing_expression_shows_an_error_and_warns_once() {
    let items = json!([
        table(0, &["=1 / (fields.n - 2)"], json!([detail()])),
        text("B", 20000, 5000, "ok")
    ]);
    let out = layout(&report(items), &rows(&[("a", 1), ("a", 2), ("a", 2)]));
    assert_eq!(out.texts()[0], ["-1", "#Error", "#Error", "ok"]);
    assert_eq!(out.warnings.len(), 1);
    assert_eq!(out.warnings[0].count, 2);
    assert_eq!(out.warnings[0].component, "T, row 1, column 1");
    assert!(out.warnings[0].message.starts_with("division by zero"));
}

#[test]
fn problems_are_all_reported() {
    let mut bad = table(0, &["=1 +", "x"], json!([detail()]));
    bad["dataset"] = "Nope".into();
    let mut colour = text("C", 0, 5000, "=globals.page");
    colour["style"]["color"] = "#zzz".into();
    let error = try_layout(&report(json!([bad, colour, text("C", 0, 1, "x")])), &rows(&[]));
    let Err(RenderError::Invalid(problems)) = error else { panic!("{error:?}") };
    let all: Vec<_> = problems.iter().map(|p| format!("{}: {}", p.component, p.message)).collect();
    for expected in [
        "T: there is no dataset \"Nope\"",
        "T: the row groups describe 1 rows but the table has 2",
        "T, row 1, column 1: text: Script is incomplete",
        "C: text: globals.page",
        "C: colour: \"#zzz\" is not a colour",
        "C: two components have this name",
    ] {
        assert!(all.iter().any(|p| p.starts_with(expected)), "missing {expected} in {all:#?}");
    }
}

#[test]
fn runaway_scripts_and_cancellation_stop_the_render() {
    let r = report(json!([text("A", 0, 5000, "=loop { }")]));
    let fonts = reporter_engine::text::Fonts::bundled();
    let soon = std::time::Instant::now() + std::time::Duration::from_millis(100);
    let mut input = common::input(&rows(&[]), &fonts);
    input.control = Arc::new(Control::with_deadline(soon));
    let result = reporter_engine::layout(&r, input);
    assert!(matches!(result, Err(RenderError::Stopped(Stop::TimedOut))));

    let input = common::input(&rows(&[]), &fonts);
    input.control.cancel();
    let result = reporter_engine::layout(&report(json!([text("A", 0, 5000, "x")])), input);
    assert!(matches!(result, Err(RenderError::Stopped(Stop::Cancelled))));
}

#[test]
fn mistakes_in_a_transform_are_found_without_data() {
    let report: reporter_engine::model::Report = serde_json::from_value(serde_json::json!({
        "schema_version": 1, "name": "R", "body": {},
        "datasets": [
            {"name": "D", "transform": "let kept = rows;\nkept.filter(|r| r.qty > )"},
            {"name": "Good", "transform": "rows.filter(|r| r.qty > params.least)"}
        ]
    }))
    .unwrap();
    let problems = reporter_engine::check(&report, &reporter_engine::text::Fonts::bundled());
    assert_eq!(problems.len(), 1);
    assert_eq!((problems[0].component.as_str(), problems[0].line), ("D, transform", 2));
}

#[test]
fn parts_of_a_text_have_their_own_look() {
    let parts = json!([
        {"text": "Total: "},
        {"text": "=sum(fields.n)", "format": "N2", "bold": true, "color": "#cc0000"},
        {"text": "\nfor "},
        {"text": "=fields.k", "italic": "=fields.n > 0", "size": 18}
    ]);
    let mut item = text("A", 0, 5000, "");
    item["parts"] = parts;
    let out = layout(&report(json!([item])), &rows(&[("Ann", 1), ("Bob", 2)]));
    assert_eq!(out.warnings, []);
    assert_eq!(out.texts(), [["Total: 3.00", "for Ann"]]);
    let prims = out.prims(0);
    let lines: Vec<_> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, line, .. } => Some(&text.lines[*line]),
            _ => None,
        })
        .collect();
    let looks = |line: usize| -> Vec<_> {
        let runs = lines[line].runs.iter();
        runs.map(|r| (r.size, r.color.unwrap().0, r.glyphs.len())).collect()
    };
    assert_eq!(looks(0), [(9.0, [0, 0, 0], 7), (9.0, [0xcc, 0, 0], 4)]);
    assert_eq!(looks(1), [(9.0, [0, 0, 0], 4), (18.0, [0, 0, 0], 3)]);
    assert!(lines[1].height > lines[0].height, "the larger part needs more room");
    // The bold part has another font, and starts where the first one ends.
    let [first, second] = &lines[0].runs[..] else { panic!() };
    assert_ne!(first.font.data.id(), second.font.data.id());
    let end = first.x + first.glyphs.iter().map(|g| g.advance).sum::<f32>();
    assert!((end - second.x).abs() < 0.01, "{end} {}", second.x);
}

#[test]
fn a_color_can_change_within_one_font() {
    let mut item = text("A", 0, 5000, "");
    item["parts"] = json!([{"text": "one"}, {"text": "two", "color": "red"}, {"text": "three"}]);
    let out = layout(&report(json!([item])), &rows(&[]));
    let Prim::Text { text, .. } = &out.prims(0)[0] else { panic!() };
    let runs: Vec<_> = text.lines[0].runs.iter().map(|r| r.glyphs.len()).collect();
    assert_eq!((runs, &*text.text), (vec![3, 3, 5], "onetwothree"));
}

#[test]
fn parts_and_a_text_do_not_mix() {
    let mut item = text("A", 0, 5000, "both");
    item["parts"] = json!([{"text": "one", "size": 0}]);
    let problems = match try_layout(&report(json!([item])), &rows(&[])) {
        Err(RenderError::Invalid(problems)) => problems,
        other => panic!("{other:?}"),
    };
    let messages: Vec<_> = problems.iter().map(|p| p.message.as_str()).collect();
    assert_eq!(
        messages,
        [
            "a text made of parts has no text or format besides them",
            "the font size must be between 1 and 500"
        ]
    );
}

/// Orders in `D`, each with its own items from `L`, 6 mm for every row.
fn orders(items: &[(&str, i64)], row: Json) -> (Report, Json) {
    let mut lines = table(
        0,
        &["item", "=fields.n"],
        json!([{"repeat": true}, {"group": {"name": "Line"}}, {}]),
    );
    lines["dataset"] = json!("L");
    lines["filter"] = json!("fields.k == outer.k");
    lines["columns"] = json!([30000]);
    lines["rows"] = json!([
        {"height": 6000, "cells": [cell("=\"item of \" + outer.k")]},
        {"height": 6000, "cells": [cell("=fields.n")]},
        {"height": 6000, "cells": [cell("=\"sum \" + sum(fields.n)")]}
    ]);
    let mut outer = table(0, &[], json!([{"repeat": true}, {"group": {"name": "Order"}}]));
    if let Some(row) = row.as_object() {
        outer["row_groups"][1].as_object_mut().unwrap().extend(row.clone());
    }
    outer["columns"] = json!([20000, 40000]);
    outer["rows"] = json!([
        {"height": 6000, "cells": [cell("Order"), cell("Items")]},
        {"height": 6000, "cells": [cell("=fields.k"), content(lines)]}
    ]);
    let mut report = report(json!([outer]));
    report.datasets.push(serde_json::from_value(json!({"name": "L"})).unwrap());
    let mut names: Vec<&str> = items.iter().map(|i| i.0).collect();
    names.dedup();
    let mut data = rows(&names.iter().map(|n| (*n, 0)).collect::<Vec<_>>());
    data["L"] = rows(items)["D"].clone();
    (report, data)
}

#[test]
fn a_table_in_a_cell_shows_the_rows_that_belong_to_it() {
    let (report, data) = orders(&[("A", 1), ("A", 2), ("B", 5)], json!({}));
    let out = layout(&report, &data);
    assert_eq!(out.warnings, []);
    let texts = &out.texts()[0];
    let expected =
        ["Order", "Items", "A", "item of A", "1", "2", "sum 3", "B", "item of B", "5", "sum 5"];
    assert_eq!(texts, &expected);
    // The row of an order is as tall as its items.
    assert_eq!(out.find("B").1 - out.find("A").1, 4 * 6000);
}

#[test]
fn a_table_in_a_cell_goes_on_with_its_headings() {
    let many: Vec<(&str, i64)> = (1..=40).map(|n| ("A", n)).collect();
    let (report, data) = orders(&many, json!({}));
    let out = layout(&report, &data);
    assert_eq!(out.warnings, []);
    let texts = out.texts();
    assert_eq!(texts.len(), 3, "{texts:?}");
    // 100 mm hold 16 rows: two headings and 14 items, and no row is cut.
    assert_eq!(texts[0].last().unwrap(), "14");
    assert_eq!(&texts[1][..4], ["Order", "Items", "item of A", "15"]);
    assert_eq!(texts[1].last().unwrap(), "28");
    assert_eq!(texts[2].last().unwrap(), "sum 820");
    let all: Vec<_> = texts.iter().flatten().filter(|t| t.parse::<i64>().is_ok()).collect();
    assert_eq!(all.len(), 40, "every item once");
    assert_eq!(out.find("15").1, 2 * 6000 + out.find("Order").1);
}

#[test]
fn a_table_in_a_cell_of_the_same_dataset_has_the_rows_of_its_group() {
    let mut inner = table(0, &["=fields.n"], json!([{"group": {"name": "Row"}}]));
    inner["name"] = json!("Inner");
    let mut outer = table(0, &[], json!([{"group": {"name": "Key", "by": ["fields.k"]}}]));
    outer["columns"] = json!([30000, 30000, 30000]);
    let share = cell("=sum(fields.n) + \" of \" + sum(fields.n, \"D\")");
    let boxed = json!({"content": {"type": "rectangle", "items": [inner]}});
    outer["rows"] = json!([{"height": 6000, "cells": [cell("=fields.k"), share, boxed]}]);
    let out = layout(&report(json!([outer])), &rows(&[("a", 1), ("b", 2), ("a", 3)]));
    assert_eq!(out.warnings, []);
    assert_eq!(out.texts()[0], ["a", "4 of 6", "1", "3", "b", "2 of 6", "2"]);
}

#[test]
fn long_tables_in_cells_start_where_there_is_room() {
    // Two orders: the second starts on the page where the first ends, and goes on twice.
    let many = (1..=10).map(|n| ("A", n)).chain((11..=45).map(|n| ("B", n)));
    let (report, data) = orders(&many.collect::<Vec<_>>(), json!({}));
    let out = layout(&report, &data);
    let texts = out.texts();
    assert_eq!(out.find("B").0, 0, "{texts:?}");
    assert_eq!(out.find("11").0, 0);
    assert_eq!(texts.len(), 4);
    let all: Vec<_> = texts.iter().flatten().filter(|t| t.parse::<i64>().is_ok()).collect();
    assert_eq!(all.len(), 45, "every item once");
    for page in &texts[1..] {
        assert_eq!(&page[..3], ["Order", "Items", "item of B"]);
    }
    // Each of the last two fits on a page, so neither is divided.
    let few = (1..=8).map(|n| ("A", n)).chain((11..=18).map(|n| ("B", n)));
    let (report, data) = orders(&few.collect::<Vec<_>>(), json!({}));
    assert_eq!(
        layout(&report, &data).find("B"),
        (1, 6000 + layout(&report, &data).find("Order").1)
    );
}

#[test]
fn an_inner_table_keeps_its_groups_together() {
    // Direct in a rectangle on the page it flows; in a cell its breaks are only reported.
    let (mut report, data) = orders(&[("A", 1), ("A", 2)], json!({}));
    let mut json = serde_json::to_value(&report).unwrap();
    json["body"]["items"][0]["rows"][1]["cells"][1]["content"]["row_groups"][1]["page_break"] =
        json!("between");
    report = serde_json::from_value(json).unwrap();
    let out = layout(&report, &data);
    assert_eq!(out.texts().len(), 1);
    assert!(out.warnings[0].message.contains("directly on the page"), "{:?}", out.warnings);
}

#[test]
fn problems_with_a_table_in_a_cell() {
    let (mut report, data) = orders(&[("A", 1)], json!({}));
    let text = serde_json::to_string(&report).unwrap().replace("\"Line\"", "\"Order\"");
    let same: Report = serde_json::from_str(&text).unwrap();
    let Err(RenderError::Invalid(problems)) = try_layout(&same, &data) else { panic!() };
    assert!(format!("{problems:?}").contains("same name"), "{problems:?}");
    // Nothing surrounds a table on the page.
    let text = serde_json::to_string(&report).unwrap().replace("\"=fields.k\"", "\"=outer.k\"");
    report = serde_json::from_str(&text).unwrap();
    let out = layout(&report, &data);
    assert!(out.warnings[0].message.contains("outer works only"), "{:?}", out.warnings);
}
