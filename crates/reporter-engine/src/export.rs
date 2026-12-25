//! Writes the tables of a report as an Excel workbook or as CSV.

use crate::control::Control;
use crate::format::Locale;
use crate::layout::{Cell, Look, Sheet};
use crate::model::Align;
use crate::value::Value;
use crate::{RenderError, Warning};
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use rust_xlsxwriter::{
    Color, DocProperties, ExcelDateTime, Format, FormatAlign, Workbook, Worksheet, XlsxError,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// What a run can produce.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputFormat {
    #[default]
    Pdf,
    Xlsx,
    Csv,
}

impl OutputFormat {
    pub const ALL: [Self; 3] = [Self::Pdf, Self::Xlsx, Self::Csv];

    /// Also the ending of its files.
    pub fn name(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Xlsx => "xlsx",
            Self::Csv => "csv",
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Self::Pdf => "application/pdf",
            Self::Xlsx => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            Self::Csv => "text/csv; charset=utf-8",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.name() == name)
    }
}

const MAX_ROWS: usize = 1_048_576;
const MAX_COLUMNS: usize = 16_384;
const MAX_TEXT: usize = 32_767;
const MAX_NAME: usize = 31;
/// Digits that every number in Excel can hold.
const EXACT_DIGITS: u32 = 15;

fn failed(e: impl std::fmt::Display) -> RenderError {
    RenderError::Export(e.to_string())
}

// CSV

/// Values without formatting: a point for decimals and dates such as 2026-01-31. Several tables
/// follow each other with an empty line between them.
pub(crate) fn csv(sheets: &[Sheet], control: &Control) -> Result<Vec<u8>, RenderError> {
    // Excel takes a file without this mark for an older encoding.
    let mut out = "\u{feff}".as_bytes().to_vec();
    for (i, sheet) in sheets.iter().enumerate() {
        if i > 0 {
            out.extend(b"\r\n");
        }
        let mut writer = csv::WriterBuilder::new()
            .terminator(csv::Terminator::CRLF)
            .flexible(true)
            .from_writer(&mut out);
        for row in &sheet.rows {
            control.check()?;
            let fields = row.iter().map(|c| c.as_ref().map(plain).unwrap_or_default());
            writer.write_record(fields).map_err(failed)?;
        }
        writer.flush().map_err(failed)?;
    }
    Ok(out)
}

/// Spreadsheets run text that starts like a formula, and the text may come from strangers.
fn plain(cell: &Cell) -> String {
    let text = cell.value.to_plain_text();
    let formula =
        matches!(cell.value, Value::Text(_)) && text.starts_with(['=', '+', '-', '@', '\t', '\r']);
    if formula && text.parse::<Decimal>().is_err() { format!("'{text}") } else { text }
}

// Excel

pub(crate) struct Info<'a> {
    pub title: &'a str,
    pub created: DateTime<Utc>,
    pub locale: &'a Locale,
}

/// What Excel stores for a value.
enum Stored<'c> {
    Number(f64),
    Bool(bool),
    Text(&'c str),
}

pub(crate) fn xlsx(
    sheets: &[Sheet],
    info: &Info,
    control: &Control,
    warnings: &mut Vec<Warning>,
) -> Result<Vec<u8>, RenderError> {
    let mut book = Workbook::new();
    let created = ExcelDateTime::from_timestamp(info.created.timestamp()).map_err(failed)?;
    let about = DocProperties::new().set_title(info.title).set_comment("Made with Niral");
    book.set_properties(&about.set_creation_datetime(&created));
    let mut names = HashSet::new();
    for sheet in sheets {
        let (rows, columns) = (sheet.rows.len(), sheet.widths.len());
        if rows > MAX_ROWS || columns > MAX_COLUMNS {
            return Err(failed(format!(
                "\"{}\" has {rows} rows and {columns} columns; Excel can hold {MAX_ROWS} and {MAX_COLUMNS}",
                sheet.name
            )));
        }
        let page = book.add_worksheet();
        page.set_name(sheet_name(&sheet.name, &mut names)).map_err(failed)?;
        let mut writer = Writer { page, info, formats: HashMap::new(), as_text: 0, cut: 0 };
        writer.sheet(sheet, control).map_err(|e| match e {
            Problem::Stop(stop) => stop,
            Problem::Excel(e) => failed(e),
        })?;
        for (count, message) in [
            (
                writer.as_text,
                "numbers or dates that Excel cannot hold exactly were written as text",
            ),
            (writer.cut, "text longer than Excel allows was shortened"),
        ] {
            if count > 0 {
                let component = sheet.name.to_string();
                warnings.push(Warning { component, message: message.into(), count });
            }
        }
    }
    book.save_to_buffer().map_err(failed)
}

enum Problem {
    Stop(RenderError),
    Excel(XlsxError),
}

impl From<XlsxError> for Problem {
    fn from(e: XlsxError) -> Self {
        Problem::Excel(e)
    }
}

struct Writer<'a> {
    page: &'a mut Worksheet,
    info: &'a Info<'a>,
    formats: HashMap<(Look, Arc<str>), Format>,
    as_text: usize,
    cut: usize,
}

impl Writer<'_> {
    fn sheet(&mut self, sheet: &Sheet, control: &Control) -> Result<(), Problem> {
        for (i, width) in sheet.widths.iter().enumerate() {
            // Two millimetres more, as cells in Excel have margins of their own.
            let pixels = (width.0 + 2000) * 96 / 25_400;
            self.page.set_column_width_pixels(i as u16, pixels.clamp(8, 1700) as u32)?;
        }
        if (1..sheet.rows.len()).contains(&sheet.head) {
            self.page.set_freeze_panes(sheet.head as u32, 0)?;
        }
        // Merging comes first, because it writes the cells it covers.
        for (rows, columns) in &sheet.spans {
            let cell = sheet.rows[rows.start][columns.start].as_ref();
            let format = cell.map_or_else(Format::new, |c| self.format(c, &Stored::Text("")));
            let (r, c) = (rows.start as u32, columns.start as u16);
            self.page.merge_range(
                r,
                c,
                rows.end as u32 - 1,
                columns.end as u16 - 1,
                "",
                &format,
            )?;
        }
        for (r, row) in sheet.rows.iter().enumerate() {
            control.check().map_err(|stop| Problem::Stop(stop.into()))?;
            for (c, cell) in row.iter().enumerate() {
                if let Some(cell) = cell {
                    self.cell(r as u32, c as u16, cell)?;
                }
            }
        }
        Ok(())
    }

    fn cell(&mut self, r: u32, c: u16, cell: &Cell) -> Result<(), Problem> {
        let stored = self.stored(cell);
        let format = self.format(cell, &stored);
        match stored {
            Stored::Number(n) => self.page.write_number_with_format(r, c, n, &format)?,
            Stored::Bool(b) => self.page.write_boolean_with_format(r, c, b, &format)?,
            Stored::Text("") => self.page.write_blank(r, c, &format)?,
            // Written as a string, so that Excel never reads it as a formula.
            Stored::Text(text) if text.encode_utf16().count() > MAX_TEXT => {
                self.cut += 1;
                let mut units = 0;
                let fits = |ch: &char| {
                    units += ch.len_utf16();
                    units <= MAX_TEXT
                };
                let short: String = text.chars().take_while(fits).collect();
                self.page.write_string_with_format(r, c, short, &format)?
            }
            Stored::Text(text) => self.page.write_string_with_format(r, c, text, &format)?,
        };
        Ok(())
    }

    fn stored<'c>(&mut self, cell: &'c Cell) -> Stored<'c> {
        let number = match &cell.value {
            Value::Bool(b) => return Stored::Bool(*b),
            Value::Text(_) | Value::Null => return Stored::Text(&cell.text),
            Value::Int(i) => number(Decimal::from(*i), cell, self.info.locale),
            Value::Decimal(d) => number(*d, cell, self.info.locale),
            Value::Date(d) => serial(d.and_time(NaiveTime::MIN)),
            Value::DateTime(t) => serial(*t),
        };
        match number {
            Some(number) => Stored::Number(number),
            None => {
                self.as_text += 1;
                Stored::Text(&cell.text)
            }
        }
    }

    fn format(&mut self, cell: &Cell, stored: &Stored) -> Format {
        let code = match stored {
            Stored::Number(_) => self.info.locale.excel_format(&cell.value, &cell.format),
            _ => String::new(),
        };
        let key = (cell.look, code.as_str().into());
        self.formats.entry(key).or_insert_with(|| style(&cell.look, &code)).clone()
    }
}

fn style(look: &Look, code: &str) -> Format {
    let color = |c: crate::display::Color| {
        let [r, g, b] = c.0.map(u32::from);
        Color::RGB(r << 16 | g << 8 | b)
    };
    let mut format = Format::new().set_align(FormatAlign::Top);
    if !look.wide {
        format = format.set_text_wrap();
    }
    if !code.is_empty() {
        format = format.set_num_format(code);
    }
    if look.bold {
        format = format.set_bold();
    }
    if look.italic {
        format = format.set_italic();
    }
    if look.color != crate::display::Color::default() {
        format = format.set_font_color(color(look.color));
    }
    if let Some(background) = look.background {
        format = format.set_background_color(color(background));
    }
    match look.align {
        Some(Align::Left) => format.set_align(FormatAlign::Left),
        Some(Align::Center) => format.set_align(FormatAlign::Center),
        Some(Align::Right) => format.set_align(FormatAlign::Right),
        Some(Align::Justify) => format.set_align(FormatAlign::Justify),
        Some(Align::Auto) | None => format,
    }
}

/// Excel keeps about 15 digits. Nothing when that would change what the reader sees.
fn number(value: Decimal, cell: &Cell, locale: &Locale) -> Option<f64> {
    let value = value.normalize();
    let digits = value.mantissa().unsigned_abs().checked_ilog10().map_or(1, |d| d + 1);
    let rounded = value.round_sf(EXACT_DIGITS)?;
    let exact = digits <= EXACT_DIGITS
        // The result of a division has as many digits as fit, so it was already rounded.
        || (digits >= 27 && value.scale() > EXACT_DIGITS)
        || (!cell.format.is_empty()
            && locale.format(&Value::Decimal(rounded), &cell.format).ok().as_deref()
                == Some(&*cell.text));
    if exact { rounded.to_f64() } else { None }
}

/// Days since the end of 1899, as Excel counts them. It takes 1900 for a leap year, so dates
/// before March of that year would be off by one.
fn serial(t: NaiveDateTime) -> Option<f64> {
    let first = NaiveDate::from_ymd_opt(1900, 3, 1)?;
    let start = NaiveDate::from_ymd_opt(1899, 12, 30)?.and_time(NaiveTime::MIN);
    if t.date() < first || t.year() > 9999 {
        return None;
    }
    Some((t - start).num_seconds() as f64 / 86_400.0)
}

/// Excel refuses some characters, long names, and names that differ only in case.
fn sheet_name(name: &str, used: &mut HashSet<String>) -> String {
    let clean: String = name
        .chars()
        .map(|c| if "[]:*?/\\".contains(c) || c.is_control() { ' ' } else { c })
        .collect();
    let clean = match clean.trim().trim_matches('\'').trim() {
        "" => "Table",
        // Excel keeps this one for itself.
        name if name.eq_ignore_ascii_case("history") => "History table",
        name => name,
    };
    let fit = |suffix: &str| {
        let mut room = MAX_NAME - suffix.len();
        let take = |c: &char| match room.checked_sub(c.len_utf16()) {
            Some(left) => {
                room = left;
                true
            }
            None => false,
        };
        let short: String = clean.chars().take_while(take).collect();
        format!("{}{suffix}", short.trim_end().trim_end_matches('\''))
    };
    let mut name = fit("");
    for i in 2.. {
        if used.insert(name.to_lowercase()) {
            break;
        }
        name = fit(&format!(" ({i})"));
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_names_are_valid_and_unique() {
        let mut used = HashSet::new();
        let mut name = |n: &str| sheet_name(n, &mut used);
        assert_eq!(name("Sales: 2025/26"), "Sales  2025 26");
        assert_eq!(name("Orders"), "Orders");
        assert_eq!(name("ORDERS"), "ORDERS (2)");
        assert_eq!(name("'quoted'"), "quoted");
        assert_eq!(name("[]"), "Table");
        let long = "x".repeat(40);
        assert_eq!(name(&long).len(), 31);
        let second = name(&long);
        assert!(second.len() == 31 && second.ends_with(" (2)"), "{second}");
        assert!(name(&"😀".repeat(20)).encode_utf16().count() <= 31);
    }
}
