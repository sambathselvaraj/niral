//! Aggregates as custom syntax, so that their argument can be evaluated once per row.

use super::context::{CacheKey, Cached, Context, RowRef, RowScope};
use super::scan::{KEYWORDS, PREFIX};
use super::{CONTEXT, decimal_of, failure, to_dynamic, to_value};
use crate::value::Value;
use rhai::{Dynamic, Engine, EvalAltResult, EvalContext, Expression};
use rust_decimal::Decimal;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, PoisonError};

type Fallible<T> = Result<T, Box<EvalAltResult>>;

/// Below this many rows, recomputing is cheaper than caching.
const CACHE_FROM: usize = 8;

pub(super) fn register(engine: &mut Engine) {
    for keyword in KEYWORDS {
        engine.register_custom_syntax_with_state_raw(
            format!("{PREFIX}{keyword}"),
            |symbols, next, _| {
                let next: &str = match (symbols.len(), symbols.last().map(|s| s.as_str())) {
                    // Rhai reads an empty argument list as one token.
                    (1, _) if next == "()" => "()",
                    (1, _) => "(",
                    (_, Some("()")) => return Ok(None),
                    (2, _) if next == ")" => ")",
                    (2, _) | (_, Some(",")) => "$expr$",
                    (_, Some(")")) => return Ok(None),
                    _ if next == "," => ",",
                    _ => ")",
                };
                Ok(Some(next.into()))
            },
            false,
            move |context, args, _| call(keyword, context, args),
        );
    }
}

fn call(keyword: &'static str, eval: &mut EvalContext, args: &[Expression]) -> Fallible<Dynamic> {
    let shared = eval
        .scope()
        .get_value::<Arc<(u32, Context)>>(CONTEXT)
        .ok_or_else(|| failure(format!("{keyword}() cannot be used here")))?;
    let (unit, context) = &*shared;

    if keyword == "lookup" {
        return lookup(context, eval, args);
    }
    let scope_only = keyword == "row_number" || (keyword == "count" && args.len() == 1);
    let named = args.last().and_then(|a| a.get_string_value());
    let (argument, scope) = match (args, named) {
        ([], _) if matches!(keyword, "count" | "row_number") => (None, None),
        ([_], Some(name)) if scope_only => (None, Some(name)),
        ([argument], _) if keyword != "row_number" => (Some(argument), None),
        ([argument, _], Some(name)) if keyword != "row_number" => (Some(argument), Some(name)),
        ([_, _, ..], _) if matches!(keyword, "min" | "max") => {
            return smallest_or_largest(keyword, eval, args);
        }
        _ => {
            return Err(failure(format!(
                "{keyword}() takes a value and, optionally, the name of a group or dataset"
            )));
        }
    };
    let scope = match scope {
        Some(name) => context
            .named_scope(name)
            .ok_or_else(|| failure(format!("there is no group or dataset \"{name}\" here")))?,
        None => context
            .default_scope()
            .ok_or_else(|| failure(format!("{keyword}() needs the name of a dataset here")))?,
    };

    match keyword {
        "row_number" => {
            let key = CacheKey { unit: 0, keyword, line: 0, column: 0, scope: scope.id };
            let mut cache = context.data.cache.lock().unwrap_or_else(PoisonError::into_inner);
            let numbers = cache.entry(key).or_insert_with(|| {
                let numbered = scope.rows.iter().zip(1..);
                Cached::PerRow(Arc::new(
                    numbered.map(|(r, n)| (*r, Dynamic::from_int(n))).collect(),
                ))
            });
            let row = context.current().and_then(|c| c.row);
            Ok(match (numbers, row) {
                (Cached::PerRow(numbers), Some(row)) => numbers.get(&row).cloned(),
                _ => None,
            }
            .unwrap_or(Dynamic::UNIT))
        }
        "count" if argument.is_none() => Ok(Dynamic::from_int(scope.rows.len() as i64)),
        _ => {
            let argument = argument.ok_or_else(|| failure(format!("{keyword}() needs a value")))?;
            let position = argument.position();
            let key = CacheKey {
                unit: *unit,
                keyword,
                line: position.line().unwrap_or(0),
                column: position.position().unwrap_or(0),
                scope: scope.id,
            };
            let running = keyword == "running_sum";
            let cached = {
                let cache = context.data.cache.lock().unwrap_or_else(PoisonError::into_inner);
                cache.get(&key).cloned()
            };
            let result = match cached {
                Some(result) => result,
                None => {
                    let result = if running {
                        running_sum(eval, argument, scope)?
                    } else {
                        Cached::One(aggregate(keyword, eval, argument, scope)?)
                    };
                    if scope.rows.len() >= CACHE_FROM {
                        let mut cache =
                            context.data.cache.lock().unwrap_or_else(PoisonError::into_inner);
                        cache.insert(key, result.clone());
                    }
                    result
                }
            };
            Ok(match result {
                Cached::One(value) => value,
                Cached::PerRow(values) => {
                    // In a group footer the running value is the group's total so far.
                    let inner = context.scopes.last().filter(|s| !s.detail && s.id != scope.id);
                    let row = match inner {
                        Some(group) => group.rows.last().copied(),
                        None => context.current().and_then(|c| c.row),
                    };
                    row.and_then(|r| values.get(&r)).cloned().unwrap_or(Dynamic::UNIT)
                }
            })
        }
    }
}

/// Evaluates `argument` with `fields` set to each row of `scope` in turn.
fn each_row(
    eval: &mut EvalContext,
    argument: &Expression,
    scope: &RowScope,
    rows: &[u32],
    mut visit: impl FnMut(u32, Dynamic) -> Fallible<()>,
) -> Fallible<()> {
    let outer = eval.scope().get_value::<Dynamic>("fields").unwrap_or_default();
    let mut result = Ok(());
    for &row in rows {
        let fields = RowRef { table: scope.table.clone(), row: Some(row) };
        eval.scope_mut().set_value("fields", fields);
        result = eval.eval_expression_tree(argument).and_then(|v| visit(row, v));
        if result.is_err() {
            break;
        }
    }
    eval.scope_mut().set_value("fields", outer);
    result
}

/// A sum that stays an integer for as long as its inputs are integers.
#[derive(Clone, Copy)]
enum Total {
    Empty,
    Int(i64),
    Decimal(Decimal),
}

impl Total {
    fn add(self, value: &Dynamic) -> Fallible<Total> {
        let overflow = || failure("the total is too large");
        if value.is_unit() {
            return Ok(self);
        }
        if let (Ok(v), Total::Empty | Total::Int(_)) = (value.as_int(), self) {
            let total = if let Total::Int(t) = self { t } else { 0 };
            return total.checked_add(v).map(Total::Int).ok_or_else(overflow);
        }
        let value = decimal_of(value)
            .ok_or_else(|| failure(format!("cannot add up a {}", value.type_name())))?;
        let total = match self {
            Total::Empty => Decimal::ZERO,
            Total::Int(t) => t.into(),
            Total::Decimal(t) => t,
        };
        total.checked_add(value).map(Total::Decimal).ok_or_else(overflow)
    }

    fn get(self) -> Dynamic {
        match self {
            Total::Empty => Dynamic::UNIT,
            Total::Int(t) => Dynamic::from_int(t),
            Total::Decimal(t) => Dynamic::from_decimal(t),
        }
    }
}

fn aggregate(
    keyword: &str,
    eval: &mut EvalContext,
    argument: &Expression,
    scope: &RowScope,
) -> Fallible<Dynamic> {
    let all = &scope.rows[..];
    let rows = match keyword {
        "first" => &all[..all.len().min(1)],
        "last" => &all[all.len().saturating_sub(1)..],
        _ => all,
    };
    let mut total = Total::Empty;
    let mut count = 0_i64;
    let mut distinct = HashSet::new();
    let mut kept: Option<Value> = None;
    each_row(eval, argument, scope, rows, |_, item| {
        if item.is_unit() {
            return Ok(());
        }
        count += 1;
        match keyword {
            "sum" | "avg" => total = total.add(&item)?,
            "count" => {}
            _ => {
                let value = to_value(item).map_err(|e| failure(e.message))?;
                match keyword {
                    "count_distinct" => {
                        distinct.insert(value.group_key());
                    }
                    _ => keep(keyword, &mut kept, value),
                }
            }
        }
        Ok(())
    })?;
    Ok(match keyword {
        "sum" => total.get(),
        "avg" => match decimal_of(&total.get()) {
            Some(total) => total
                .checked_div(count.into())
                .map_or(Dynamic::UNIT, |d| Dynamic::from_decimal(d.normalize())),
            None => Dynamic::UNIT,
        },
        "count" => Dynamic::from_int(count),
        "count_distinct" => Dynamic::from_int(distinct.len() as i64),
        _ => kept.as_ref().map_or(Dynamic::UNIT, to_dynamic),
    })
}

/// Tracks the running minimum or maximum. For `first` and `last` there is only one value.
fn keep(keyword: &str, kept: &mut Option<Value>, value: Value) {
    let replace = match (&kept, keyword) {
        (Some(old), "min") => value.sort_cmp(old) == Ordering::Less,
        (Some(old), _) => value.sort_cmp(old) == Ordering::Greater,
        (None, _) => true,
    };
    if replace {
        *kept = Some(value);
    }
}

fn running_sum(
    eval: &mut EvalContext,
    argument: &Expression,
    scope: &RowScope,
) -> Fallible<Cached> {
    let mut total = Total::Empty;
    let mut values = HashMap::with_capacity(scope.rows.len());
    each_row(eval, argument, scope, &scope.rows, |row, item| {
        total = total.add(&item)?;
        values.insert(row, total.get());
        Ok(())
    })?;
    Ok(Cached::PerRow(Arc::new(values)))
}

/// `min(a, b, ...)` over plain values, ignoring nulls.
fn smallest_or_largest(
    keyword: &str,
    eval: &mut EvalContext,
    args: &[Expression],
) -> Fallible<Dynamic> {
    let mut kept = None;
    for arg in args {
        let value = to_value(eval.eval_expression_tree(arg)?).map_err(|e| failure(e.message))?;
        if !value.is_null() {
            keep(keyword, &mut kept, value);
        }
    }
    Ok(kept.as_ref().map_or(Dynamic::UNIT, to_dynamic))
}

/// `lookup(key, "Dataset", "key_column", "result_column")`: the first match, or null.
fn lookup(context: &Context, eval: &mut EvalContext, args: &[Expression]) -> Fallible<Dynamic> {
    let [key, names @ ..] = args else {
        return Err(failure("lookup() needs a key, a dataset, a key column and a result column"));
    };
    let mut texts = Vec::with_capacity(3);
    for name in names {
        let text = eval.eval_expression_tree(name)?.into_immutable_string();
        texts.push(text.map_err(|t| failure(format!("lookup() needs a name, not a {t}")))?);
    }
    let [dataset, key_column, result_column] = &texts[..] else {
        return Err(failure("lookup() needs a key, a dataset, a key column and a result column"));
    };
    let scope = context
        .data
        .get(dataset)
        .ok_or_else(|| failure(format!("there is no dataset \"{dataset}\"")))?;
    let table = &scope.table;
    for column in [key_column, result_column] {
        if !table.columns().iter().any(|c| c.name == column.as_str()) {
            return Err(failure(format!("dataset \"{dataset}\" has no column \"{column}\"")));
        }
    }
    let key = to_value(eval.eval_expression_tree(key)?).map_err(|e| failure(e.message))?;
    if key.is_null() {
        return Ok(Dynamic::UNIT);
    }
    let index = {
        let mut lookups = context.data.lookups.lock().unwrap_or_else(PoisonError::into_inner);
        lookups
            .entry((dataset.to_string(), key_column.to_string()))
            .or_insert_with(|| {
                let mut index = HashMap::new();
                for row in 0..table.rows().len() {
                    if let Some(value) = table.get(row, key_column) {
                        index.entry(value.clone().group_key()).or_insert(row as u32);
                    }
                }
                Arc::new(index)
            })
            .clone()
    };
    let row = index.get(&key.group_key());
    Ok(row.and_then(|r| table.get(*r as usize, result_column)).map_or(Dynamic::UNIT, to_dynamic))
}
