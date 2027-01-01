//! Writes the script that makes the same report as a definition, and the definition itself in a
//! form that is short enough to read.

use super::convert::{MARK, quoted_text};
use crate::expr::function_texts;
use crate::model::{Item, Report, Section, Slot, Style};
use crate::value::parse_decimal;
use rust_decimal::Decimal;
use serde::Serialize;
use serde_json::{Map, Value as Json};
use std::sync::LazyLock;

const WIDTH: usize = 100;

/// The script of a report. One that is already made by a script keeps it.
pub fn write(report: &Report) -> String {
    if let Some(design) = &report.design {
        return design.clone();
    }
    let mut out = String::from("// Declared when the report is saved.\n");
    let mut line = |text: String| {
        out.push_str(&text);
        out.push('\n');
    };
    line(format!("report.page = {};", text(&report.page, Place::Item, "", 0)));
    line(format!("report.locale = {};", text(&report.locale, Place::Declared, "", 0)));
    for parameter in &report.parameters {
        let mut parameter = parameter.clone();
        if let Some(Json::String(default)) = &mut parameter.default
            && let Some(source) = default.strip_prefix('=')
        {
            *default = format!("{MARK}{source}");
        }
        line(format!("report.add_parameter({});", text(&parameter, Place::Declared, "", 0)));
    }
    for dataset in &report.datasets {
        line(format!("report.add_dataset({});", text(dataset, Place::Declared, "", 0)));
    }
    line("\n// Runs every time the report runs.\nfn layout(report, params, data) {".into());
    let sections = [
        ("page_header", &report.page_header),
        ("body", &report.body),
        ("page_footer", &report.page_footer),
    ];
    let sections: Vec<String> = sections.into_iter().filter_map(section).collect();
    line(sections.join("\n\n"));
    line("}".into());
    let functions = functions(&report.script);
    if !functions.is_empty() {
        line(format!("\n{functions}"));
    }
    out
}

/// The definition as JSON, without what would be assumed anyway. `read_definition` gives the same
/// report back.
pub fn write_definition(report: &Report) -> String {
    const ORDER: [&str; 11] = [
        "schema_version",
        "name",
        "page",
        "locale",
        "parameters",
        "datasets",
        "script",
        "design",
        "page_header",
        "body",
        "page_footer",
    ];
    let json = serde_json::to_value(report).unwrap_or_default();
    let parts = ORDER.iter().filter(|key| match &json[**key] {
        Json::Null => false,
        Json::String(s) => !s.is_empty(),
        Json::Array(items) => !items.is_empty(),
        Json::Object(section) => {
            **key == "body"
                || section.get("height") != Some(&0.into())
                || section["items"] != Json::Array(Vec::new())
        }
        _ => true,
    });
    let parts: Vec<String> = parts
        .map(|key| {
            let place = match *key {
                "parameters" | "datasets" => Place::Declared,
                _ => Place::Item,
            };
            format!("\"{key}\": {}", definition(&json[*key], place, "", 1))
        })
        .collect();
    format!("{{\n    {}\n}}\n", parts.join(",\n    "))
}

fn definition(json: &Json, place: Place, key: &str, depth: usize) -> String {
    match json {
        Json::Number(n) if place == Place::Item && !n.is_i64() => {
            n.as_f64().map_or_else(|| n.to_string(), |f| (f as f32).to_string())
        }
        Json::Array(items) => {
            let items: Vec<_> =
                items.iter().map(|i| definition(i, place, key, depth + 1)).collect();
            wrap("[", &items, "]", depth, "")
        }
        Json::Object(map) => {
            let entries: Vec<_> = kept(map, key, place)
                .into_iter()
                .map(|k| format!("\"{k}\": {}", definition(&map[k], place, k, depth + 1)))
                .collect();
            wrap("{", &entries, "}", depth, "")
        }
        other => other.to_string(),
    }
}

/// Only its functions count in a report script. Here, anything else would run.
fn functions(script: &str) -> String {
    let functions = function_texts(script);
    if !functions.other_code {
        return script.trim().to_owned();
    }
    functions.found.into_iter().map(|(_, text)| text).collect::<Vec<_>>().join("\n\n")
}

fn section((name, section): (&str, &Section)) -> Option<String> {
    let mut lines = Vec::new();
    if section.height.0 != 0 {
        lines.push(format!("    report.{name}.height = {};", length(section.height.0)));
    }
    for item in &section.items {
        lines.push(format!("    report.{name}.add({});", component(item)));
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn component(item: &Item) -> String {
    let mut item = item.clone();
    item.expressions(&mut |slot, text| match slot {
        Slot::Marked => {
            if let Some(source) = text.strip_prefix('=') {
                *text = format!("{MARK}{source}");
            }
        }
        Slot::Always => *text = format!("{MARK}{text}"),
    });
    text(&item, Place::Item, "", 1)
}

/// What kind of thing is being written.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// Settings, parameters and datasets.
    Declared,
    /// Page and components, which have lengths and many properties that are rarely set.
    Item,
}

fn text(part: &impl Serialize, place: Place, key: &str, depth: usize) -> String {
    // The definition was read from JSON, so it can be written as JSON.
    let json = serde_json::to_value(part).unwrap_or_default();
    value(&json, place, key, depth)
}

const LENGTHS: [&str; 13] = [
    "x",
    "y",
    "width",
    "height",
    "margin_top",
    "margin_right",
    "margin_bottom",
    "margin_left",
    "padding",
    "thickness",
    "columns",
    "row_header_widths",
    "column_header_heights",
];

fn length(um: i64) -> String {
    if um == 0 { "0".into() } else { format!("mm({})", Decimal::new(um, 3).normalize()) }
}

fn value(json: &Json, place: Place, key: &str, depth: usize) -> String {
    match json {
        Json::Null => "()".into(),
        Json::Bool(b) => b.to_string(),
        Json::Number(n) => match n.as_i64() {
            Some(um) if place == Place::Item && LENGTHS.contains(&key) => length(um),
            Some(whole) => whole.to_string(),
            // Font sizes have the precision of an `f32`.
            None if place == Place::Item => {
                n.as_f64().map_or_else(|| n.to_string(), |f| (f as f32).to_string())
            }
            None => {
                let number = n.to_string();
                parse_decimal(&number).map_or(number, |d| d.to_string())
            }
        },
        Json::String(s) => match s.strip_prefix(MARK) {
            Some(source) => format!("expr({})", string(source)),
            None => string(s),
        },
        Json::Array(items) => {
            let items: Vec<_> = items.iter().map(|i| value(i, place, key, depth + 1)).collect();
            wrap("[", &items, "]", depth, ",")
        }
        Json::Object(map) => {
            let entries: Vec<_> = kept(map, key, place)
                .into_iter()
                .map(|k| {
                    // The parameters of another report can have any name.
                    let free = key == "parameters";
                    let quoted = free || RESERVED.contains(&k.as_str());
                    let name = if quoted { quoted_text(k) } else { k.clone() };
                    format!("{name}: {}", value(&map[k], place, k, depth + 1))
                })
                .collect();
            wrap("#{", &entries, "}", depth, ",")
        }
    }
}

/// The properties worth writing, in the order they are written.
fn kept<'a>(map: &'a Map<String, Json>, name: &str, place: Place) -> Vec<&'a String> {
    let mut keys: Vec<&String> = map
        .iter()
        // All of those that another report is given count.
        .filter(|(k, v)| name == "parameters" || !is_usual(map, k, v, name, place))
        .map(|e| e.0)
        .collect();
    keys.sort_by_key(|k| ORDER.iter().position(|o| o == k).unwrap_or(ORDER.len()));
    keys
}

/// On one line if it fits. `last` follows the last part if it does not.
fn wrap(open: &str, parts: &[String], close: &str, depth: usize, last: &str) -> String {
    if parts.is_empty() {
        return format!("{open}{close}");
    }
    let space = if open == "#{" { " " } else { "" };
    let length: usize = parts.iter().map(|p| p.len() + 2).sum();
    if length + depth * 4 < WIDTH && !parts.iter().any(|p| p.contains('\n')) {
        return format!("{open}{space}{}{space}{close}", parts.join(", "));
    }
    let indent = "    ".repeat(depth + 1);
    let lines = parts.join(&format!(",\n{indent}"));
    format!("{open}\n{indent}{lines}{last}\n{}{close}", "    ".repeat(depth))
}

/// As it is between `#"` and `"#` when it would need many backslashes.
fn string(text: &str) -> String {
    let readable = !text.chars().any(|c| c.is_control() && c != '\n' && c != '\t');
    if !readable || !text.contains(['"', '\\', '\n']) {
        return quoted_text(text);
    }
    let mut hashes = String::from("#");
    while text.contains(&format!("\"{hashes}")) {
        hashes.push('#');
    }
    format!("{hashes}\"{text}\"{hashes}")
}

/// Words the language keeps for itself, among the names of properties.
const RESERVED: [&str; 1] = ["default"];

/// The properties people look for first. The rest follows in alphabetical order.
const ORDER: [&str; 28] = [
    "type",
    "name",
    "label",
    "new_page",
    "x",
    "y",
    "width",
    "height",
    "text",
    "parts",
    "value",
    "format",
    "dataset",
    "filter",
    "by",
    "count",
    "form",
    "category",
    "category_filter",
    "values",
    "title",
    "connection",
    "sql",
    "style",
    "group",
    "header",
    "columns",
    "rows",
];

/// Whether a property can be left out because it says what would be assumed anyway.
fn is_usual(owner: &Map<String, Json>, key: &str, value: &Json, name: &str, place: Place) -> bool {
    static STYLE: LazyLock<Json> =
        LazyLock::new(|| serde_json::to_value(Style::default()).unwrap_or_default());
    if name == "style" && key != "border" {
        return STYLE[key] == *value;
    }
    match value {
        // A choice can mean "no value".
        Json::Null => key != "value",
        Json::Bool(true) => key == "visible",
        Json::Bool(false) => {
            matches!(
                key,
                "multi"
                    | "required"
                    | "any"
                    | "distinct"
                    | "descending"
                    | "percent"
                    | "smallest"
                    | "zoned"
                    | "optional"
            ) || matches!(key, "stacked" | "show_values" | "repeat" | "keep_together")
        }
        Json::Number(n) => match key {
            "col_span" => n.as_u64() == Some(1),
            "text_size" => n.as_f64() == Some(8.0),
            "x" | "y" => n.as_i64() == Some(0),
            _ => false,
        },
        Json::String(s) => match key {
            "page_break" => s == "none",
            "legend" => s == "bottom",
            "fit" => s == "contain",
            "other_label" => s == "Other",
            "title" => s.is_empty(),
            _ => false,
        },
        Json::Array(items) => {
            items.is_empty()
                && match key {
                    "column_types" | "filters" | "sort" | "children" | "by" | "colors" => true,
                    "row_header_widths" | "column_header_heights" | "column_groups" => true,
                    "items" => owner.get("type").is_some_and(|t| t == "rectangle"),
                    _ => false,
                }
        }
        Json::Object(map) => {
            place == Place::Item
                && matches!(key, "style" | "border" | "corner")
                && map.iter().all(|(k, v)| is_usual(map, k, v, key, place))
        }
    }
}
