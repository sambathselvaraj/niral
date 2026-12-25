//! Turning values into display text for a locale.

use crate::model::LocaleSettings;
use crate::value::Value;
use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use chrono_tz::Tz;
use rust_decimal::{Decimal, RoundingStrategy};
use std::borrow::Cow;
use std::sync::Arc;

struct Language {
    tag: &'static str,
    decimal: char,
    group: char,
    /// Digits per group after the first group of three: 3 almost everywhere, 2 in India.
    later_groups: usize,
    /// `¤` is the currency symbol and `n` the number.
    currency: &'static str,
    percent: &'static str,
    short_date: &'static str,
    long_date: &'static str,
    time: &'static str,
    months: [&'static str; 12],
    months_short: [&'static str; 12],
    days: [&'static str; 7],
}

const EN_MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const EN_MONTHS_SHORT: [&str; 12] =
    ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const EN_DAYS: [&str; 7] =
    ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

static LANGUAGES: [Language; 6] = [
    Language {
        tag: "en-US",
        decimal: '.',
        group: ',',
        later_groups: 3,
        currency: "¤n",
        percent: "n%",
        short_date: "MM/dd/yyyy",
        long_date: "MMMM d, yyyy",
        time: "h:mm tt",
        months: EN_MONTHS,
        months_short: EN_MONTHS_SHORT,
        days: EN_DAYS,
    },
    Language {
        tag: "en-GB",
        decimal: '.',
        group: ',',
        later_groups: 3,
        currency: "¤n",
        percent: "n%",
        short_date: "dd/MM/yyyy",
        long_date: "d MMMM yyyy",
        time: "HH:mm",
        months: EN_MONTHS,
        months_short: EN_MONTHS_SHORT,
        days: EN_DAYS,
    },
    Language {
        tag: "en-IN",
        decimal: '.',
        group: ',',
        later_groups: 2,
        currency: "¤n",
        percent: "n%",
        short_date: "dd/MM/yyyy",
        long_date: "d MMMM yyyy",
        time: "h:mm tt",
        months: EN_MONTHS,
        months_short: EN_MONTHS_SHORT,
        days: EN_DAYS,
    },
    Language {
        tag: "de-DE",
        decimal: ',',
        group: '.',
        later_groups: 3,
        currency: "n\u{a0}¤",
        percent: "n\u{a0}%",
        short_date: "dd.MM.yyyy",
        long_date: "d. MMMM yyyy",
        time: "HH:mm",
        months: [
            "Januar",
            "Februar",
            "März",
            "April",
            "Mai",
            "Juni",
            "Juli",
            "August",
            "September",
            "Oktober",
            "November",
            "Dezember",
        ],
        months_short: [
            "Jan.", "Feb.", "März", "Apr.", "Mai", "Juni", "Juli", "Aug.", "Sept.", "Okt.", "Nov.",
            "Dez.",
        ],
        days: ["Montag", "Dienstag", "Mittwoch", "Donnerstag", "Freitag", "Samstag", "Sonntag"],
    },
    Language {
        tag: "fr-FR",
        decimal: ',',
        group: '\u{202f}',
        later_groups: 3,
        currency: "n\u{a0}¤",
        percent: "n\u{a0}%",
        short_date: "dd/MM/yyyy",
        long_date: "d MMMM yyyy",
        time: "HH:mm",
        months: [
            "janvier",
            "février",
            "mars",
            "avril",
            "mai",
            "juin",
            "juillet",
            "août",
            "septembre",
            "octobre",
            "novembre",
            "décembre",
        ],
        months_short: [
            "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.",
            "nov.", "déc.",
        ],
        days: ["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"],
    },
    Language {
        tag: "es-ES",
        decimal: ',',
        group: '.',
        later_groups: 3,
        currency: "n\u{a0}¤",
        percent: "n\u{a0}%",
        short_date: "dd/MM/yyyy",
        long_date: "d 'de' MMMM 'de' yyyy",
        time: "HH:mm",
        months: [
            "enero",
            "febrero",
            "marzo",
            "abril",
            "mayo",
            "junio",
            "julio",
            "agosto",
            "septiembre",
            "octubre",
            "noviembre",
            "diciembre",
        ],
        months_short: [
            "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic",
        ],
        days: ["lunes", "martes", "miércoles", "jueves", "viernes", "sábado", "domingo"],
    },
];

/// Resolved [`LocaleSettings`].
#[derive(Clone)]
pub struct Locale {
    language: &'static Language,
    symbol: String,
    pub time_zone: Tz,
}

impl Locale {
    pub fn new(settings: &LocaleSettings) -> Result<Self, String> {
        let language = LANGUAGES.iter().find(|l| l.tag == settings.language).ok_or_else(|| {
            let known: Vec<_> = LANGUAGES.iter().map(|l| l.tag).collect();
            format!("language \"{}\" is not one of {}", settings.language, known.join(", "))
        })?;
        let time_zone = settings
            .time_zone
            .parse()
            .map_err(|_| format!("\"{}\" is not a known time zone", settings.time_zone))?;
        let symbol = match settings.currency.as_str() {
            "USD" => "$",
            "EUR" => "€",
            "GBP" => "£",
            "INR" => "₹",
            "JPY" => "¥",
            code if code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase()) => code,
            code => return Err(format!("\"{code}\" is not a three-letter currency code")),
        };
        Ok(Locale { language, symbol: symbol.into(), time_zone })
    }

    /// Formats a value. An empty format picks a sensible default for the type.
    pub fn format(&self, value: &Value, format: &str) -> Result<String, String> {
        let bad = || format!("format \"{format}\" does not apply to a {} value", value.type_name());
        match value {
            Value::Null => Ok(String::new()),
            Value::Text(t) if format.is_empty() => Ok(t.to_string()),
            Value::Bool(b) if format.is_empty() => Ok(b.to_string()),
            Value::Text(_) | Value::Bool(_) => Err(bad()),
            Value::Int(i) if format.is_empty() => Ok(i.to_string()),
            Value::Decimal(d) if format.is_empty() => {
                Ok(d.to_string().replace('.', &self.language.decimal.to_string()))
            }
            Value::Int(_) | Value::Decimal(_) => {
                let number = value.as_decimal().ok_or_else(bad)?;
                self.format_number(number, format).ok_or_else(bad)
            }
            Value::Date(d) => Ok(self.format_date(
                d.and_time(NaiveTime::MIN),
                if format.is_empty() { "d" } else { format },
            )),
            Value::DateTime(t) => {
                Ok(self.format_date(*t, if format.is_empty() { "g" } else { format }))
            }
        }
    }

    fn format_number(&self, number: Decimal, format: &str) -> Option<String> {
        let kind = format.chars().next()?;
        if matches!(kind, 'N' | 'C' | 'P' | 'F') {
            let digits = &format[1..];
            let places: u32 = if digits.is_empty() { 2 } else { digits.parse().ok()? };
            if places > 28 {
                return None;
            }
            let number =
                if kind == 'P' { number.checked_mul(Decimal::ONE_HUNDRED)? } else { number };
            let text = self.digits(number.abs(), places as usize, places as usize, 1, kind != 'F');
            let body = match kind {
                'C' => self.language.currency.replace('n', &text).replace('¤', &self.symbol),
                'P' => self.language.percent.replace('n', &text),
                _ => text,
            };
            return Some(sign(number, places, body));
        }

        // Custom pattern such as `#,##0.00` or `0.0# kg`.
        let start = format.find(['0', '#'])?;
        let end = format.rfind(['0', '#'])? + 1;
        let pattern = &format[start..end];
        if !pattern.chars().all(|c| matches!(c, '0' | '#' | ',' | '.')) {
            return None;
        }
        let (whole, fraction) = pattern.split_once('.').unwrap_or((pattern, ""));
        if fraction.contains(['.', ',']) {
            return None;
        }
        let text = self.digits(
            number.abs(),
            fraction.matches('0').count(),
            fraction.len(),
            whole.matches('0').count(),
            whole.contains(','),
        );
        let body = format!("{}{text}{}", &format[..start], &format[end..]);
        Some(sign(number, fraction.len() as u32, body))
    }

    /// `number` must not be negative.
    fn digits(
        &self,
        number: Decimal,
        min_places: usize,
        max_places: usize,
        min_whole: usize,
        grouped: bool,
    ) -> String {
        let rounded = round(number, max_places as u32).to_string();
        let (whole, fraction) = rounded.split_once('.').unwrap_or((&rounded, ""));
        let whole = format!("{:0>min_whole$}", if whole == "0" { "" } else { whole });
        let mut fraction = fraction.trim_end_matches('0').to_owned();
        while fraction.len() < min_places {
            fraction.push('0');
        }

        let mut out = String::with_capacity(whole.len() * 2 + fraction.len());
        for (i, digit) in whole.chars().enumerate() {
            let left = whole.len() - i;
            let boundary = left == 3 || (left > 3 && (left - 3) % self.language.later_groups == 0);
            if grouped && i > 0 && boundary {
                out.push(self.language.group);
            }
            out.push(digit);
        }
        if !fraction.is_empty() {
            out.push(self.language.decimal);
            out.push_str(&fraction);
        }
        out
    }

    fn date_pattern<'f>(&self, format: &'f str) -> Cow<'f, str> {
        let l = self.language;
        match format {
            "d" => l.short_date.into(),
            "D" => l.long_date.into(),
            "t" => l.time.into(),
            "g" => format!("{} {}", l.short_date, l.time).into(),
            custom => custom.into(),
        }
    }

    fn format_date(&self, t: NaiveDateTime, format: &str) -> String {
        let l = self.language;
        let pattern = self.date_pattern(format);
        let mut out = String::new();
        let mut rest = &*pattern;
        while let Some(c) = rest.chars().next() {
            if c == '\'' {
                let quoted = &rest[1..];
                let end = quoted.find('\'').unwrap_or(quoted.len());
                out.push_str(&quoted[..end]);
                rest = quoted.get(end + 1..).unwrap_or("");
                continue;
            }
            let run = rest.len() - rest.trim_start_matches(c).len();
            match (c, run / c.len_utf8()) {
                ('y', 2) => out.push_str(&format!("{:02}", t.year().rem_euclid(100))),
                ('y', _) => out.push_str(&format!("{:04}", t.year())),
                ('M', 1) => out.push_str(&t.month().to_string()),
                ('M', 2) => out.push_str(&format!("{:02}", t.month())),
                ('M', 3) => out.push_str(l.months_short[t.month0() as usize]),
                ('M', _) => out.push_str(l.months[t.month0() as usize]),
                ('d', 1) => out.push_str(&t.day().to_string()),
                ('d', 2) => out.push_str(&format!("{:02}", t.day())),
                ('d', n) => {
                    let day = l.days[t.weekday().num_days_from_monday() as usize];
                    out.extend(day.chars().take(if n == 3 { 3 } else { usize::MAX }));
                }
                ('H', 1) => out.push_str(&t.hour().to_string()),
                ('H', _) => out.push_str(&format!("{:02}", t.hour())),
                ('h', 1) => out.push_str(&t.hour12().1.to_string()),
                ('h', _) => out.push_str(&format!("{:02}", t.hour12().1)),
                ('m', 1) => out.push_str(&t.minute().to_string()),
                ('m', _) => out.push_str(&format!("{:02}", t.minute())),
                ('s', 1) => out.push_str(&t.second().to_string()),
                ('s', _) => out.push_str(&format!("{:02}", t.second())),
                ('t', _) => out.push_str(if t.hour12().0 { "PM" } else { "AM" }),
                _ => out.push_str(&rest[..run]),
            }
            rest = &rest[run..];
        }
        out
    }
}

impl Locale {
    /// The part of a value that its format shows. A date shown as "Feb" is only that: the day
    /// behind it belongs to whichever record came first, and readers of the pages never see it.
    pub fn shown(&self, value: Value, format: &str, text: &Arc<str>) -> Value {
        let date = match &value {
            Value::Date(d) => *d,
            Value::DateTime(t) => t.date(),
            _ => return value,
        };
        if format.is_empty() {
            return value;
        }
        let pattern = self.date_pattern(format);
        // Every second part is quoted text.
        let letters: String = pattern.split('\'').step_by(2).collect::<Vec<_>>().join(" ");
        let weekday = letters.replace("dddd", "").replace("ddd", "");
        if !(weekday.contains('d') && letters.contains('M') && letters.contains('y')) {
            return Value::Text(text.clone());
        }
        if letters.contains(['H', 'h']) { value } else { Value::Date(date) }
    }

    /// The number format that makes Excel show a value the same way.
    pub fn excel_format(&self, value: &Value, format: &str) -> String {
        match value {
            Value::Int(_) | Value::Decimal(_) => self.excel_number(format),
            Value::Date(_) => {
                excel_date(self.date_pattern(if format.is_empty() { "d" } else { format }).as_ref())
            }
            Value::DateTime(_) => {
                excel_date(self.date_pattern(if format.is_empty() { "g" } else { format }).as_ref())
            }
            Value::Null | Value::Bool(_) | Value::Text(_) => String::new(),
        }
    }

    fn excel_number(&self, format: &str) -> String {
        let Some(kind) = format.chars().next() else { return String::new() };
        if !matches!(kind, 'N' | 'C' | 'P' | 'F') {
            let start = format.find(['0', '#']).unwrap_or(0);
            let end = format.rfind(['0', '#']).map_or(0, |i| i + 1).max(start);
            let (before, after) = (excel_text(&format[..start]), excel_text(&format[end..]));
            return format!("{before}{}{after}", &format[start..end]);
        }
        let places = if format.len() == 1 { 2 } else { format[1..].parse().unwrap_or(2) };
        let mut number = String::from(if kind == 'F' { "0" } else { "#,##0" });
        if places > 0 {
            number.push('.');
            number.push_str(&"0".repeat(places));
        }
        let around = match kind {
            'C' => self.language.currency,
            'P' => self.language.percent,
            _ => "n",
        };
        let part = |c: char| match c {
            'n' => number.clone(),
            // Excel multiplies by a hundred itself when it sees this sign.
            '%' => "%".to_owned(),
            '¤' => excel_text(&self.symbol),
            other => excel_text(other.encode_utf8(&mut [0; 4])),
        };
        around.chars().map(part).collect()
    }
}

/// Text that Excel shows as it is.
fn excel_text(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    // A quote cannot be escaped inside quotes.
    let parts =
        text.split('"').map(|p| if p.is_empty() { String::new() } else { format!("\"{p}\"") });
    parts.collect::<Vec<_>>().join("\\\"")
}

fn excel_date(pattern: &str) -> String {
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(c) = rest.chars().next() {
        if c == '\'' {
            let quoted = &rest[1..];
            let end = quoted.find('\'').unwrap_or(quoted.len());
            out.push_str(&excel_text(&quoted[..end]));
            rest = quoted.get(end + 1..).unwrap_or("");
            continue;
        }
        let run = rest.len() - rest.trim_start_matches(c).len();
        let count = run / c.len_utf8();
        let part = |letter: &str, most: usize| letter.repeat(count.min(most));
        match c {
            'y' => out.push_str(if count == 2 { "yy" } else { "yyyy" }),
            'M' => out.push_str(&part("m", 4)),
            'd' => out.push_str(&part("d", 4)),
            'H' | 'h' => out.push_str(&part("h", 2)),
            'm' => out.push_str(&part("m", 2)),
            's' => out.push_str(&part("s", 2)),
            't' => out.push_str("AM/PM"),
            ' ' | '/' | '-' | ':' | '.' | ',' => out.push_str(&rest[..run]),
            _ => out.push_str(&excel_text(&rest[..run])),
        }
        rest = &rest[run..];
    }
    out
}

fn round(number: Decimal, places: u32) -> Decimal {
    number.round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero)
}

/// Adds a minus sign unless the number rounds to zero.
fn sign(number: Decimal, places: u32, body: String) -> String {
    if number.is_sign_negative() && !round(number, places).is_zero() {
        format!("-{body}")
    } else {
        body
    }
}

/// The current date and time in a time zone.
pub fn local(at: chrono::DateTime<chrono::Utc>, tz: Tz) -> NaiveDateTime {
    at.with_timezone(&tz).naive_local()
}

pub fn date(year: i32, month: u32, day: u32) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn locale(language: &str, currency: &str) -> Locale {
        Locale::new(&LocaleSettings {
            language: language.into(),
            currency: currency.into(),
            time_zone: "UTC".into(),
        })
        .unwrap()
    }

    fn number(text: &str) -> Value {
        Value::Decimal(text.parse().unwrap())
    }

    #[test]
    fn numbers() {
        let us = locale("en-US", "USD");
        for (value, format, expected) in [
            ("1234567.891", "N2", "1,234,567.89"),
            ("1234567.891", "F1", "1234567.9"),
            ("-1234.5", "C2", "-$1,234.50"),
            ("0.125", "P1", "12.5%"),
            ("2.5", "N0", "3"),
            ("-0.001", "N2", "0.00"),
            ("0.5", "#,##0.00", "0.50"),
            ("0.5", "#.##", ".5"),
            ("12", "0000", "0012"),
            ("1234.5", "#,##0.0# kg", "1,234.5 kg"),
            ("1.10", "", "1.10"),
        ] {
            assert_eq!(us.format(&number(value), format).unwrap(), expected, "{value} {format}");
        }
    }

    #[test]
    fn locales() {
        let n = number("12345678.9");
        assert_eq!(locale("en-IN", "INR").format(&n, "C2").unwrap(), "₹1,23,45,678.90");
        assert_eq!(locale("de-DE", "EUR").format(&n, "C2").unwrap(), "12.345.678,90\u{a0}€");
        assert_eq!(locale("en-GB", "CHF").format(&n, "C0").unwrap(), "CHF12,345,679");
    }

    #[test]
    fn dates() {
        let us = locale("en-US", "USD");
        let t = Value::DateTime(date(2026, 3, 5).unwrap().and_hms_opt(14, 7, 9).unwrap());
        assert_eq!(us.format(&t, "").unwrap(), "03/05/2026 2:07 PM");
        assert_eq!(us.format(&t, "yyyy-MM-dd HH:mm:ss").unwrap(), "2026-03-05 14:07:09");
        assert_eq!(us.format(&t, "ddd d MMM yy").unwrap(), "Thu 5 Mar 26");
        assert_eq!(locale("es-ES", "EUR").format(&t, "D").unwrap(), "5 de marzo de 2026");
    }

    #[test]
    fn mismatches_and_nulls() {
        let us = locale("en-US", "USD");
        assert_eq!(us.format(&Value::Null, "N2").unwrap(), "");
        assert!(us.format(&Value::Text("x".into()), "N2").is_err());
        assert!(us.format(&number("1"), "yyyy").is_err());
        assert!(us.format(&number("1"), "N99").is_err());
        assert!(
            Locale::new(&LocaleSettings { language: "xx".into(), ..Default::default() }).is_err()
        );
    }
}
