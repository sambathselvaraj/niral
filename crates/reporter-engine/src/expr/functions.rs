//! Operators and functions available in every expression and script.

use super::{failure, to_value};
use crate::format::Locale;
use crate::value::{Value, parse_datetime};
use chrono::{Datelike, Days, Months, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Timelike};
use rhai::{Array, Dynamic, Engine, EvalAltResult, ImmutableString};
use rust_decimal::{Decimal, RoundingStrategy};

type Fallible<T> = Result<T, Box<EvalAltResult>>;

pub(super) fn register(engine: &mut Engine, run_at: NaiveDateTime, locale: Locale) {
    nulls(engine);
    numbers(engine);
    texts(engine);
    dates(engine, run_at);
    engine.register_fn("format", move |value: Dynamic, format: &str| -> Fallible<String> {
        let value = to_value(value).map_err(|e| failure(e.message))?;
        locale.format(&value, format).map_err(failure)
    });
    engine.register_fn("text", |value: Dynamic| -> Fallible<String> {
        Ok(to_value(value).map_err(|e| failure(e.message))?.to_plain_text())
    });
}

fn nulls(engine: &mut Engine) {
    macro_rules! with_null {
        ($($t:ty),*) => {$(
            for op in ["+", "-", "*", "/", "%"] {
                engine.register_fn(op, |_: (), _: $t| ());
                engine.register_fn(op, |_: $t, _: ()| ());
            }
            compare_null!($t);
        )*};
    }
    macro_rules! compare_null {
        ($($t:ty),*) => {$(
            for op in ["<", ">", "<=", ">="] {
                engine.register_fn(op, |_: (), _: $t| false);
                engine.register_fn(op, |_: $t, _: ()| false);
            }
        )*};
    }
    with_null!(i64, Decimal);
    compare_null!(ImmutableString, NaiveDate, NaiveDateTime);
    for op in ["+", "-", "*", "/", "%"] {
        engine.register_fn(op, |_: (), _: ()| ());
    }
    for op in ["<", ">", "<=", ">="] {
        engine.register_fn(op, |_: (), _: ()| false);
    }
    engine.register_fn("-", |_: ()| ());
    engine.register_fn("+", |a: ImmutableString, _: ()| a);
    engine.register_fn("+", |_: (), b: ImmutableString| b);
}

fn divide(a: Decimal, b: Decimal) -> Fallible<Decimal> {
    if b.is_zero() {
        return Err(failure("division by zero"));
    }
    a.checked_div(b).map(|d| d.normalize()).ok_or_else(|| failure("the result is too large"))
}

fn places(places: i64) -> Fallible<u32> {
    u32::try_from(places)
        .ok()
        .filter(|p| *p <= 28)
        .ok_or_else(|| failure("decimal places must be between 0 and 28"))
}

fn round(value: Decimal, n: i64) -> Fallible<Decimal> {
    Ok(value.round_dp_with_strategy(places(n)?, RoundingStrategy::MidpointAwayFromZero))
}

/// Rhai's own `trim` and `replace` change a variable instead of giving a result.
fn texts(engine: &mut Engine) {
    engine.register_fn("trimmed", |text: &str| text.trim().to_owned());
    engine.register_fn("trimmed", |_: ()| ());
    engine.register_fn("replaced", |text: &str, from: &str, to: &str| -> Fallible<String> {
        if from.is_empty() {
            return Ok(text.to_owned());
        }
        // Checked before the text is made, because it can grow a lot.
        let size = text.len() + text.matches(from).count() * to.len();
        if size > super::MAX_STRING {
            return Err(failure("the text is too long"));
        }
        Ok(text.replace(from, to))
    });
    engine.register_fn("replaced", |_: (), _: &str, _: &str| ());
    engine.register_fn("like", |text: &str, pattern: &str| like(text, pattern));
    engine.register_fn("like", |_: (), _: &str| false);
    engine.register_fn("join", |items: Array, separator: &str| -> Fallible<String> {
        let mut out = String::new();
        for (i, item) in items.into_iter().enumerate() {
            if i > 0 {
                out.push_str(separator);
            }
            out.push_str(&to_value(item).map_err(|e| failure(e.message))?.to_plain_text());
            if out.len() > super::MAX_STRING {
                return Err(failure("the text is too long"));
            }
        }
        Ok(out)
    });
}

/// `*` stands for any text, `?` for one character, `#` for a digit, and `[a-f]` or `[!a-f]` for
/// one that is in the list or not. The same as in Visual Basic, where SSRS has it from.
fn like(text: &str, pattern: &str) -> Fallible<bool> {
    enum Part {
        Any,
        One,
        Digit,
        Is(char),
        /// The ranges, and whether the character has to be in one of them.
        In(Vec<(char, char)>, bool),
    }
    let mut parts = Vec::new();
    let mut rest = pattern.chars();
    while let Some(c) = rest.next() {
        parts.push(match c {
            '*' if matches!(parts.last(), Some(Part::Any)) => continue,
            '*' => Part::Any,
            '?' => Part::One,
            '#' => Part::Digit,
            '[' => {
                let (list, after) =
                    rest.as_str().split_once(']').ok_or_else(|| failure("a ] is missing"))?;
                rest = after.chars();
                // An empty list stands for nothing at all.
                if list.is_empty() {
                    continue;
                }
                let inside = list.strip_prefix('!').filter(|l| !l.is_empty());
                let all: Vec<char> = inside.unwrap_or(list).chars().collect();
                let (mut ranges, mut i) = (Vec::new(), 0);
                while let Some(&from) = all.get(i) {
                    let to = all.get(i + 2).copied().filter(|_| all.get(i + 1) == Some(&'-'));
                    ranges.push((from, to.unwrap_or(from)));
                    i += if to.is_some() { 3 } else { 1 };
                }
                Part::In(ranges, inside.is_none())
            }
            c => Part::Is(c),
        });
    }
    // It may have to try every part at every character.
    if text.len().saturating_mul(parts.len()) > 10_000_000 {
        return Err(failure("the text or the pattern is too long"));
    }
    let text: Vec<char> = text.chars().collect();
    let (mut t, mut p) = (0, 0);
    // Where to go on when the text after the last `*` does not fit: with one character more in it.
    let mut again: Option<(usize, usize)> = None;
    while let Some(c) = text.get(t) {
        let fits = match parts.get(p) {
            Some(Part::Any) => {
                again = Some((t, p));
                p += 1;
                continue;
            }
            Some(Part::One) => true,
            Some(Part::Digit) => c.is_ascii_digit(),
            Some(Part::Is(wanted)) => c == wanted,
            Some(Part::In(ranges, yes)) => {
                ranges.iter().any(|(from, to)| (from..=to).contains(&c)) == *yes
            }
            None => false,
        };
        if fits {
            (t, p) = (t + 1, p + 1);
        } else if let Some((from, star)) = &mut again {
            *from += 1;
            (t, p) = (*from, *star + 1);
        } else {
            return Ok(false);
        }
    }
    Ok(parts[p..].iter().all(|p| matches!(p, Part::Any)))
}

fn numbers(engine: &mut Engine) {
    engine.register_fn("/", |a: i64, b: i64| divide(a.into(), b.into()));
    engine.register_fn("/", |a: i64, b: Decimal| divide(a.into(), b));
    engine.register_fn("/", |a: Decimal, b: i64| divide(a, b.into()));
    engine.register_fn("/", divide);
    engine.register_fn("int_div", |a: i64, b: i64| -> Fallible<i64> {
        a.checked_div(b).ok_or_else(|| failure("division by zero"))
    });
    engine.register_fn("round", |v: i64| v);
    engine.register_fn("round", |v: i64, _: i64| v);
    engine.register_fn("round", |v: Decimal| round(v, 0));
    engine.register_fn("round", round);
    engine.register_fn("round", |_: ()| ());
    engine.register_fn("round", |_: (), _: i64| ());
    // As banks and Visual Basic do it: 0.5 becomes 0, and 1.5 becomes 2.
    engine.register_fn("round_even", |v: i64, _: i64| v);
    engine.register_fn("round_even", |v: Decimal, n: i64| -> Fallible<Decimal> {
        Ok(v.round_dp_with_strategy(places(n)?, RoundingStrategy::MidpointNearestEven))
    });
    engine.register_fn("round_even", |_: (), _: i64| ());
    // Rhai has these for decimals only.
    engine.register_fn("floor", |v: i64| v);
    engine.register_fn("ceiling", |v: i64| v);
    engine.register_fn("number", |v: i64| v);
    engine.register_fn("number", |v: Decimal| v);
    engine.register_fn("number", |_: ()| ());
    engine.register_fn("number", |text: &str| -> Fallible<Decimal> {
        text.trim().parse().map_err(|_| failure(format!("\"{text}\" is not a number")))
    });
}

fn midnight(date: NaiveDate) -> NaiveDateTime {
    date.and_time(NaiveTime::MIN)
}

fn shift_months(date: NaiveDate, months: i64) -> Fallible<NaiveDate> {
    let amount = u32::try_from(months.unsigned_abs()).map(Months::new);
    amount
        .ok()
        .and_then(
            |m| if months < 0 { date.checked_sub_months(m) } else { date.checked_add_months(m) },
        )
        .ok_or_else(|| failure("the date is out of range"))
}

fn shift_days(date: NaiveDate, days: i64) -> Fallible<NaiveDate> {
    let amount = Days::new(days.unsigned_abs());
    if days < 0 { date.checked_sub_days(amount) } else { date.checked_add_days(amount) }
        .ok_or_else(|| failure("the date is out of range"))
}

fn parse(text: &str) -> Fallible<NaiveDateTime> {
    parse_datetime(text)
        .ok_or_else(|| failure(format!("\"{text}\" is not a date such as 2026-01-31")))
}

fn dates(engine: &mut Engine, run_at: NaiveDateTime) {
    engine.register_type_with_name::<NaiveDate>("date");
    engine.register_type_with_name::<NaiveDateTime>("datetime");

    macro_rules! compare {
        ($($op:literal $method:ident),*) => {$(
            engine.register_fn($op, |a: NaiveDate, b: NaiveDate| a.$method(&b));
            engine.register_fn($op, |a: NaiveDateTime, b: NaiveDateTime| a.$method(&b));
            engine.register_fn($op, |a: NaiveDate, b: NaiveDateTime| midnight(a).$method(&b));
            engine.register_fn($op, |a: NaiveDateTime, b: NaiveDate| a.$method(&midnight(b)));
        )*};
    }
    compare!("==" eq, "!=" ne, "<" lt, "<=" le, ">" gt, ">=" ge);

    // One helper per date-like type, with null passing straight through.
    macro_rules! parts {
        ($($t:ty),*) => {$(
            engine.register_get("year", |d: &mut $t| i64::from(d.year()));
            engine.register_get("month", |d: &mut $t| i64::from(d.month()));
            engine.register_get("day", |d: &mut $t| i64::from(d.day()));
            engine.register_get("quarter", |d: &mut $t| i64::from(d.month0() / 3 + 1));
            engine.register_get("weekday", |d: &mut $t| {
                i64::from(d.weekday().number_from_monday())
            });
            engine.register_fn("+", |a: ImmutableString, d: $t| format!("{a}{d}"));
            engine.register_fn("+", |d: $t, b: ImmutableString| format!("{d}{b}"));
        )*};
    }
    parts!(NaiveDate, NaiveDateTime);
    // Parts of a missing date are missing too.
    for part in ["year", "month", "day", "quarter", "weekday", "hour", "minute", "second"] {
        engine.register_get(part, |_: &mut ()| ());
    }
    engine.register_get("hour", |t: &mut NaiveDateTime| i64::from(t.hour()));
    engine.register_get("minute", |t: &mut NaiveDateTime| i64::from(t.minute()));
    engine.register_get("second", |t: &mut NaiveDateTime| i64::from(t.second()));

    engine.register_fn("today", move || run_at.date());
    engine.register_fn("now", move || run_at);
    engine.register_fn("date", |text: &str| Ok::<_, Box<EvalAltResult>>(parse(text)?.date()));
    engine.register_fn("date", |y: i64, m: i64, d: i64| -> Fallible<NaiveDate> {
        let parts = (i32::try_from(y), u32::try_from(m), u32::try_from(d));
        let (Ok(y), Ok(m), Ok(d)) = parts else { return Err(failure("that is not a real date")) };
        NaiveDate::from_ymd_opt(y, m, d).ok_or_else(|| failure("that is not a real date"))
    });
    engine.register_fn("datetime", parse);
    engine.register_fn("date_of", |t: NaiveDateTime| t.date());
    engine.register_fn("date_of", |d: NaiveDate| d);
    engine.register_fn("date_of", |_: ()| ());

    let first = |d: NaiveDate| d.with_day(1).unwrap_or(d);
    engine.register_fn("start_of_month", first);
    engine.register_fn("start_of_month", move |t: NaiveDateTime| first(t.date()));
    engine.register_fn("start_of_month", |_: ()| ());
    engine.register_fn("add_days", shift_days);
    engine.register_fn("add_days", |t: NaiveDateTime, n: i64| -> Fallible<NaiveDateTime> {
        Ok(shift_days(t.date(), n)?.and_time(t.time()))
    });
    engine.register_fn("add_days", |_: (), _: i64| ());
    engine.register_fn("add_months", shift_months);
    engine.register_fn("add_months", |t: NaiveDateTime, n: i64| -> Fallible<NaiveDateTime> {
        Ok(shift_months(t.date(), n)?.and_time(t.time()))
    });
    engine.register_fn("add_months", |_: (), _: i64| ());
    let shift_minutes = |t: NaiveDateTime, n: i64| -> Fallible<NaiveDateTime> {
        TimeDelta::try_minutes(n)
            .and_then(|d| t.checked_add_signed(d))
            .ok_or_else(|| failure("the date is out of range"))
    };
    engine.register_fn("add_minutes", shift_minutes);
    engine.register_fn("add_minutes", move |d: NaiveDate, n: i64| shift_minutes(midnight(d), n));
    engine.register_fn("add_minutes", |_: (), _: i64| ());

    engine.register_fn("days_between", |a: Dynamic, b: Dynamic| -> Fallible<Dynamic> {
        let day = |v: Dynamic| match to_value(v) {
            Ok(Value::Date(d)) => Ok(Some(d)),
            Ok(Value::DateTime(t)) => Ok(Some(t.date())),
            Ok(Value::Null) => Ok(None),
            _ => Err(failure("days_between needs two dates")),
        };
        Ok(match (day(a)?, day(b)?) {
            (Some(a), Some(b)) => Dynamic::from_int((b - a).num_days()),
            _ => Dynamic::UNIT,
        })
    });
}
