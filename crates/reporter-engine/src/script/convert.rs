//! Values of a script as parts of a report definition, with mistakes explained.

use super::Fallible;
use crate::expr::{failure, to_value};
use crate::model::{Item, Parameter, Report, Slot};
use crate::value::Value;
use rhai::{Array, Dynamic, ImmutableString, Map};
use rust_decimal::prelude::ToPrimitive;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Number, Value as Json};

/// Made by `expr`. Nothing else becomes code, so text from a parameter or a database that
/// happens to start with `=` is printed and not run.
#[derive(Clone, Debug)]
pub(super) struct Formula(pub ImmutableString);

/// Starts an expression on its way through JSON. Other texts lose it.
pub(super) const MARK: char = '\u{1}';

/// A value as it is written in an expression.
pub(super) fn quoted(value: &Value) -> String {
    match value {
        Value::Null => "()".into(),
        Value::Int(i) if *i < 0 => format!("({i})"),
        Value::Decimal(d) => {
            let whole = if d.scale() == 0 && d.to_i64().is_none() { ".0" } else { "" };
            if d.is_sign_negative() { format!("({d}{whole})") } else { format!("{d}{whole}") }
        }
        Value::Date(_) => format!("date(\"{}\")", value.to_plain_text()),
        Value::DateTime(t) => format!("datetime(\"{}\")", t.format("%Y-%m-%dT%H:%M:%S%.f")),
        Value::Text(text) => quoted_text(text),
        other => other.to_plain_text(),
    }
}

pub(super) fn quoted_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// What is being converted, which decides what may be given as a number or a date.
#[derive(Clone, Copy, PartialEq)]
enum Within {
    Declared,
    Item,
    /// The parts of a text.
    Parts,
    /// The values for the parameters of another report.
    Values,
}

pub(super) fn json(value: &Dynamic) -> Fallible<Json> {
    convert(value, Within::Declared)
}

pub(super) fn plain_json(map: Map) -> Fallible<Json> {
    object(&map, Within::Declared)
}

/// A component. Numbers and dates given as its text keep their kind, so that they are
/// formatted and aligned as such.
pub(super) fn item_json(map: Map) -> Fallible<Json> {
    object(&map, Within::Item)
}

fn marked(source: &str) -> Json {
    format!("{MARK}{source}").into()
}

fn convert(value: &Dynamic, within: Within) -> Fallible<Json> {
    if let Some(formula) = value.read_lock::<Formula>() {
        return Ok(marked(&formula.0));
    }
    if within == Within::Values && !value.is_map() {
        return given(value);
    }
    if let Some(items) = value.read_lock::<Array>() {
        return items.iter().map(|i| convert(i, within)).collect();
    }
    if let Some(map) = value.read_lock::<Map>() {
        return object(&map, within);
    }
    Ok(match to_value(value.clone()).map_err(|e| failure(e.message))? {
        Value::Null => Json::Null,
        Value::Bool(b) => b.into(),
        Value::Int(i) => i.into(),
        Value::Decimal(d) => match d.to_i64().filter(|_| d.scale() == 0) {
            Some(i) => i.into(),
            None => {
                let number = d.to_string().parse().ok().and_then(Number::from_f64);
                Json::Number(number.ok_or_else(|| failure("the number is too large"))?)
            }
        },
        other => other.to_plain_text().trim_start_matches(MARK).into(),
    })
}

/// A value for a parameter. Everything except a text goes on as an expression, which keeps its kind.
fn given(value: &Dynamic) -> Fallible<Json> {
    let one = |v: &Dynamic| to_value(v.clone()).map_err(|e| failure(e.message));
    if let Some(items) = value.read_lock::<Array>() {
        let items: Vec<_> = items.iter().map(|i| Ok(quoted(&one(i)?))).collect::<Fallible<_>>()?;
        return Ok(marked(&format!("[{}]", items.join(", "))));
    }
    Ok(match one(value)? {
        Value::Text(text) => text.trim_start_matches(MARK).into(),
        other => marked(&quoted(&other)),
    })
}

fn object(map: &Map, within: Within) -> Fallible<Json> {
    let kind = map.get("type").and_then(|t| t.clone().into_immutable_string().ok());
    let mut out = serde_json::Map::new();
    for (key, value) in map {
        let printed = match (within, kind.as_deref()) {
            (Within::Item, Some("text")) | (Within::Parts, _) => key == "text",
            (Within::Item, Some("barcode")) => key == "value",
            (Within::Item, Some("chart")) => key == "title",
            _ => false,
        };
        let single = if printed { to_value(value.clone()).ok() } else { None };
        let json = match single {
            Some(Value::Null) => "".into(),
            Some(single) if !matches!(single, Value::Text(_)) => match key.as_str() {
                "text" => marked(&quoted(&single)),
                _ => single.to_plain_text().into(),
            },
            _ if within == Within::Item && key == "parts" => convert(value, Within::Parts)?,
            _ if kind.as_deref() == Some("subreport") && key == "parameters" => {
                convert(value, Within::Values)?
            }
            _ => convert(value, within)?,
        };
        out.insert(key.to_string(), json);
    }
    Ok(Json::Object(out))
}

/// A flat part of the definition as a map to change and give back.
pub(super) fn from_json(part: &impl Serialize) -> Map {
    let Ok(Json::Object(part)) = serde_json::to_value(part) else { return Map::new() };
    part.into_iter()
        .map(|(key, value)| {
            let value = match value {
                Json::Number(n) => n.as_i64().map_or(Dynamic::UNIT, Dynamic::from_int),
                Json::String(s) => s.into(),
                _ => Dynamic::UNIT,
            };
            (key.into(), value)
        })
        .collect()
}

/// Turns JSON into part of a definition. Several of its types skip what they do not know,
/// which would hide a misspelled property.
pub(super) fn read<T: DeserializeOwned + Serialize>(json: Json, what: &str) -> Fallible<T> {
    let value = parse(&json, what)?;
    known(&json, &value, what)?;
    Ok(value)
}

fn parse<T: DeserializeOwned>(json: &Json, what: &str) -> Fallible<T> {
    T::deserialize(json).map_err(|e| failure(format!("{what}: {e}").replace(MARK, "")))
}

/// Reads a definition written by hand, and refuses properties that would be skipped.
pub fn read_definition(text: &str) -> Result<Report, String> {
    let given: Json = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let report: Report = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let kept = serde_json::to_value(&report).map_err(|e| e.to_string())?;
    compare(&given, &kept, "")?;
    Ok(report)
}

fn known(given: &Json, value: &impl Serialize, what: &str) -> Fallible<()> {
    let kept = serde_json::to_value(value).map_err(|e| failure(e.to_string()))?;
    compare(given, &kept, "").map_err(|message| failure(format!("{what}: {message}")))
}

/// Finds properties that were given but not kept, and expressions where none can be.
fn compare(given: &Json, kept: &Json, at: &str) -> Result<(), String> {
    match (given, kept) {
        (Json::Object(given), Json::Object(kept)) => given.iter().try_for_each(|(key, value)| {
            match kept.get(key) {
                Some(kept) => compare(value, kept, key),
                // Left out when it is not set.
                None if key == "new_page" || value.is_null() && is_look(key) => Ok(()),
                None if key == "parts" && *value == Json::Array(Vec::new()) => Ok(()),
                None => Err(format!("there is no property \"{key}\" here")),
            }
        }),
        (Json::Array(given), Json::Array(kept)) => {
            given.iter().zip(kept).try_for_each(|(given, kept)| compare(given, kept, at))
        }
        (_, Json::String(kept)) if kept.starts_with(MARK) => {
            Err(format!("\"{at}\" cannot be an expression"))
        }
        _ => Ok(()),
    }
}

/// What the part of a text can leave to the whole text.
fn is_look(key: &str) -> bool {
    matches!(key, "format" | "font" | "size" | "bold" | "italic" | "color")
}

pub(super) fn read_item(json: Json) -> Fallible<Item> {
    let name = json["name"].as_str().unwrap_or("component").trim_start_matches(MARK).to_owned();
    let mut item: Item = parse(&json, &name)?;
    let mut mistake = None;
    item.expressions(&mut |slot, text| match (slot, text.strip_prefix(MARK)) {
        (Slot::Marked, Some(source)) => {
            *text = format!("={}", source.strip_prefix('=').unwrap_or(source));
        }
        (Slot::Marked, None) if text.starts_with('=') => *text = format!("={}", quoted_text(text)),
        (Slot::Marked, None) => {}
        (Slot::Always, Some(source)) => *text = source.to_owned(),
        (Slot::Always, None) => {
            mistake.get_or_insert_with(|| {
                format!("{name}: this has to be an expression: expr({})", quoted_text(text))
            });
        }
    });
    if let Some(message) = mistake {
        return Err(failure(message));
    }
    known(&json, &item, &name)?;
    Ok(item)
}

pub(super) fn read_parameter(mut json: Json) -> Fallible<Parameter> {
    let name = json["name"].as_str().unwrap_or("parameter").to_owned();
    if let Some(Json::String(default)) = json.get_mut("default") {
        if let Some(source) = default.strip_prefix(MARK) {
            *default = format!("={}", source.strip_prefix('=').unwrap_or(source));
        } else if default.starts_with('=') {
            *default = format!("={}", quoted_text(default));
        }
    }
    read(json, &name)
}
