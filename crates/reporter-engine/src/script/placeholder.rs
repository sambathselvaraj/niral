//! Lets `layout` run before there is any data. Every field gives a stand-in such as
//! `[customer]`, which goes through calculations and texts unchanged.

use super::Fallible;
use super::rows::Rows;
use crate::expr::{Params, Placeholder, RowRef, parameter};
use rhai::{Array, Dynamic, Engine, ImmutableString};
use std::collections::HashSet;

/// Replaces what reads data. Adds no new names, because all engines share one list of them.
/// `missing` are the parameters that have only a stand-in as well.
pub(super) fn register(engine: &mut Engine, missing: HashSet<String>) {
    let field = |name: &str| Placeholder(format!("[{name}]").into());
    engine.register_indexer_get(move |_: &mut RowRef, name: ImmutableString| field(&name));
    engine.register_fn("distinct", move |_: &mut Rows, column: &str| -> Array {
        vec![Dynamic::from(field(column))]
    });
    engine.register_fn("matching", |rows: &mut Rows, _: &str, _: Dynamic| rows.clone());
    engine.register_indexer_get(
        move |params: &mut Params, name: ImmutableString| -> Fallible<Dynamic> {
            let value = parameter(params, &name)?;
            if !missing.contains(name.as_str()) {
                return Ok(value);
            }
            let stand_in = |v: &Dynamic| Dynamic::from(Placeholder(v.to_string().into()));
            Ok(match value.read_lock::<Array>() {
                Some(items) => items.iter().map(stand_in).collect::<Array>().into(),
                None => stand_in(&value),
            })
        },
    );
    // A date, for example, has a year.
    engine.register_indexer_get(|p: &mut Placeholder, _: ImmutableString| p.clone());

    for name in ["+", "-", "*", "/", "%", "min", "max", "days_between"] {
        engine.register_fn(name, |a: Placeholder, _: Dynamic| a);
        engine.register_fn(name, |_: Dynamic, b: Placeholder| b);
        engine.register_fn(name, |a: Placeholder, _: Placeholder| a);
    }
    engine.register_fn("+", |a: Placeholder, b: ImmutableString| format!("{}{b}", a.0));
    engine.register_fn("+", |a: ImmutableString, b: Placeholder| format!("{a}{}", b.0));
    for name in [
        "-",
        "abs",
        "round",
        "floor",
        "ceiling",
        "number",
        "trimmed",
        "to_upper",
        "to_lower",
        "date_of",
        "start_of_month",
    ] {
        engine.register_fn(name, |p: Placeholder| p);
    }
    for name in ["round", "round_even", "add_days", "add_months", "add_minutes", "format"] {
        engine.register_fn(name, |p: Placeholder, _: Dynamic| p);
    }
    engine.register_fn("replaced", |p: Placeholder, _: Dynamic, _: Dynamic| p);
    for name in ["to_string", "to_debug"] {
        engine.register_fn(name, |p: &mut Placeholder| p.0.clone());
    }

    // Equal to nothing and neither more nor less, so that `while n > 0` ends.
    engine.register_fn("!", |_: Placeholder| false);
    for name in ["==", "<", ">", "<=", ">=", "contains", "starts_with", "ends_with"] {
        engine.register_fn(name, |_: Placeholder, _: Dynamic| false);
        engine.register_fn(name, |_: Dynamic, _: Placeholder| false);
        engine.register_fn(name, |_: Placeholder, _: Placeholder| false);
    }
    engine.register_fn("!=", |_: Placeholder, _: Dynamic| true);
    engine.register_fn("!=", |_: Dynamic, _: Placeholder| true);
    engine.register_fn("!=", |_: Placeholder, _: Placeholder| true);
}
