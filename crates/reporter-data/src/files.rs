//! CSV, Excel and JSON files.

use crate::{DataError, Limits, MAX_TEXT};
use calamine::{Data, DataType as _, Reader, Xlsx, XlsxError};
use reporter_engine::value::{DataTable, Value, parse_datetime, parse_decimal};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    Csv,
    Xlsx,
    Json,
}

/// A small spreadsheet file can unpack to far more than this.
const MAX_UNPACKED: u64 = 300_000_000;

/// An empty cell takes a place in memory too, so a tiny file could ask for billions.
const MAX_COLUMNS: usize = 2_000;
const MAX_CELLS: usize = 10_000_000;

/// To be called before there is any room for the rows.
fn check_size(columns: usize, rows: usize) -> Result<(), DataError> {
    if columns > MAX_COLUMNS {
        return Err(invalid(format!(
            "the file has {columns} columns, and a dataset can have up to {MAX_COLUMNS}"
        )));
    }
    if columns.saturating_mul(rows) > MAX_CELLS { Err(DataError::TooLarge) } else { Ok(()) }
}

impl FileKind {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
            "csv" | "tsv" | "txt" => Some(FileKind::Csv),
            "xlsx" | "xlsm" => Some(FileKind::Xlsx),
            "json" => Some(FileKind::Json),
            _ => None,
        }
    }
}

fn invalid(message: impl Into<String>) -> DataError {
    DataError::Invalid(message.into())
}

/// Reads a file. `sheet` names a worksheet and `path` leads to the rows in a JSON file.
pub fn read(
    kind: FileKind,
    bytes: &[u8],
    sheet: Option<&str>,
    path: Option<&str>,
    limits: Limits,
) -> Result<DataTable, DataError> {
    match kind {
        FileKind::Csv => csv(bytes, limits),
        FileKind::Xlsx => xlsx(bytes, sheet, limits),
        FileKind::Json => json(bytes, path, limits),
    }
}

/// Makes empty and repeated headings usable as column names.
fn headings(
    raw: impl Iterator<Item = String>,
) -> Vec<(String, Option<reporter_engine::model::DataType>)> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    raw.enumerate()
        .map(|(i, name)| {
            let name = match name.trim() {
                "" => format!("Column {}", i + 1),
                name => name.to_owned(),
            };
            let count = seen.entry(name.clone()).or_insert(0);
            *count += 1;
            (if *count > 1 { format!("{name} ({count})") } else { name }, None)
        })
        .collect()
}

fn csv(bytes: &[u8], limits: Limits) -> Result<DataTable, DataError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| invalid("the file is not UTF-8 text; save it as \"CSV UTF-8\""))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let first = text.lines().next().unwrap_or("");
    let count = |d: u8| first.bytes().filter(|b| *b == d).count();
    let delimiter = b",;\t".iter().copied().rev().max_by_key(|d| count(*d)).unwrap_or(b',');
    let mut reader = ::csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .flexible(true)
        .from_reader(text.as_bytes());
    let bad = |e: ::csv::Error| invalid(format!("the file cannot be read: {e}"));
    let columns = headings(reader.headers().map_err(bad)?.iter().map(str::to_owned));
    check_size(columns.len(), 0)?;
    let mut rows: Vec<Vec<Value>> = Vec::new();
    for record in reader.records() {
        let record = record.map_err(bad)?;
        if rows.len() == limits.rows {
            return Err(DataError::TooManyRows(limits.rows));
        }
        if record.len() > columns.len() {
            return Err(invalid(format!("row {} has more values than headings", rows.len() + 1)));
        }
        check_size(columns.len(), rows.len() + 1)?;
        let cell = |i| match record.get(i) {
            None | Some("") => Value::Null,
            Some(text) => Value::Text(text.into()),
        };
        rows.push((0..columns.len()).map(cell).collect());
    }
    for i in 0..columns.len() {
        recognise(&mut rows, i);
    }
    DataTable::inferred(columns, rows).map_err(DataError::Invalid)
}

type Recogniser = dyn Fn(&str) -> Option<Value>;

/// Gives a text column a more specific type, if every value in it agrees.
fn recognise(rows: &mut [Vec<Value>], column: usize) {
    let integer = |t: &str| {
        // A leading zero means a code, such as a postcode, and not a number.
        let digits = t.strip_prefix('-').unwrap_or(t);
        let plain = digits == "0" || !digits.starts_with(['0', '+']);
        if plain { t.parse().ok().map(Value::Int) } else { None }
    };
    let decimal = |t: &str| {
        let digits = t.strip_prefix('-').unwrap_or(t);
        let plain = digits.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            && !(digits.starts_with('0') && digits.len() > 1 && !digits.starts_with("0."));
        if plain { parse_decimal(t).map(Value::Decimal) } else { None }
    };
    let boolean = |t: &str| match t.to_ascii_lowercase().as_str() {
        "true" => Some(Value::Bool(true)),
        "false" => Some(Value::Bool(false)),
        _ => None,
    };
    let date = |t: &str| {
        let time = parse_datetime(t)?;
        Some(if t.len() == 10 { Value::Date(time.date()) } else { Value::DateTime(time) })
    };
    let kinds: [&Recogniser; 4] = [&integer, &decimal, &boolean, &date];
    for kind in kinds {
        let convert = |v: &Value| match v {
            Value::Text(t) => kind(t.trim()),
            other => Some(other.clone()),
        };
        let converted: Option<Vec<Value>> = rows.iter().map(|r| convert(&r[column])).collect();
        if let Some(converted) = converted {
            for (row, value) in rows.iter_mut().zip(converted) {
                row[column] = value;
            }
            return;
        }
    }
}

fn check_unpacked(bytes: &[u8]) -> Result<(), DataError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|_| invalid("the file is not an Excel workbook (.xlsx)"))?;
    let mut total = 0_u64;
    for i in 0..archive.len() {
        let entry = archive.by_index_raw(i).map_err(|_| invalid("the workbook is damaged"))?;
        total = total.saturating_add(entry.size());
    }
    if total > MAX_UNPACKED { Err(invalid("the workbook is too large")) } else { Ok(()) }
}

fn xlsx(bytes: &[u8], sheet: Option<&str>, limits: Limits) -> Result<DataTable, DataError> {
    check_unpacked(bytes)?;
    let mut book = Xlsx::new(Cursor::new(bytes))
        .map_err(|_| invalid("the file is not an Excel workbook (.xlsx)"))?;
    let names = book.sheet_names();
    let name = match sheet {
        Some(sheet) => names.iter().find(|n| *n == sheet).ok_or_else(|| {
            invalid(format!("there is no sheet \"{sheet}\"; found {}", names.join(", ")))
        })?,
        None => names.first().ok_or_else(|| invalid("the workbook has no sheets"))?,
    };
    let name = name.clone();
    let cells = cells(&mut book, &name, limits)?;
    let used = || cells.values().flatten().map(|(column, _)| *column);
    let first = used().min().unwrap_or(0);
    let width = used().max().map_or(0, |last| (last - first) as usize + 1);
    check_size(width, cells.len())?;
    let mut source = cells.into_values();
    let mut heads = vec![String::new(); width];
    for (column, cell) in source.next().into_iter().flatten() {
        heads[(column - first) as usize] = cell.to_string();
    }
    let columns = headings(heads.into_iter());
    let mut rows = Vec::with_capacity(source.len());
    for cells in source {
        let mut row = vec![Value::Null; width];
        for (column, cell) in cells {
            let i = (column - first) as usize;
            row[i] = excel(&cell).map_err(|m| {
                invalid(format!("row {}, column \"{}\": {m}", rows.len() + 1, columns[i].0))
            })?;
        }
        rows.push(row);
    }
    DataTable::inferred(columns, rows).map_err(DataError::Invalid)
}

/// The cells of a sheet that hold something, by row and then by column. Only those, because two
/// cells can be far apart.
fn cells(
    book: &mut Xlsx<Cursor<&[u8]>>,
    sheet: &str,
    limits: Limits,
) -> Result<BTreeMap<u32, Vec<(u32, Data)>>, DataError> {
    let bad = |e: XlsxError| invalid(format!("the sheet \"{sheet}\" cannot be read: {e}"));
    let mut reader = match book.worksheet_cells_reader(sheet) {
        Ok(reader) => reader,
        // A sheet that is only a chart.
        Err(XlsxError::NotAWorksheet(_)) => return Ok(BTreeMap::new()),
        Err(e) => return Err(bad(e)),
    };
    let mut rows: BTreeMap<u32, Vec<(u32, Data)>> = BTreeMap::new();
    let mut count = 0;
    while let Some(cell) = reader.next_cell().map_err(bad)? {
        let value = Data::from(cell.get_value().clone());
        if value.is_empty() {
            continue;
        }
        count += 1;
        if count > MAX_CELLS {
            return Err(DataError::TooLarge);
        }
        let (row, column) = cell.get_position();
        rows.entry(row).or_default().push((column, value));
        // One of them has the headings.
        if rows.len() > limits.rows.saturating_add(1) {
            return Err(DataError::TooManyRows(limits.rows));
        }
    }
    Ok(rows)
}

fn excel(cell: &Data) -> Result<Value, String> {
    Ok(match cell {
        Data::Empty => Value::Null,
        Data::Int(i) => Value::Int(*i),
        Data::Bool(b) => Value::Bool(*b),
        // Excel stores every number as a float, so 3 arrives as 3.0.
        Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => Value::Int(*f as i64),
        Data::Float(f) => {
            Value::Decimal(parse_decimal(&f.to_string()).ok_or("the number is out of range")?)
        }
        Data::DateTime(_) | Data::DateTimeIso(_) => {
            let time = cell.as_datetime().ok_or("the date cannot be read")?;
            let midnight = time.time() == chrono::NaiveTime::MIN;
            if midnight { Value::Date(time.date()) } else { Value::DateTime(time) }
        }
        Data::Error(e) => return Err(format!("the cell holds the error {e}")),
        other => {
            let text = other.to_string();
            match text.len() {
                0 => Value::Null,
                n if n > MAX_TEXT => return Err("the text is too long".into()),
                _ => Value::Text(text.into()),
            }
        }
    })
}

fn json(bytes: &[u8], path: Option<&str>, limits: Limits) -> Result<DataTable, DataError> {
    use serde_json::Value as Json;
    let root: Json = serde_json::from_slice(bytes)
        .map_err(|e| invalid(format!("the file is not valid JSON: {e}")))?;
    let mut found = &root;
    for step in path.unwrap_or("").split('.').filter(|s| !s.is_empty()) {
        let next = match found {
            Json::Array(items) => step.parse::<usize>().ok().and_then(|i| items.get(i)),
            other => other.get(step),
        };
        found = next.ok_or_else(|| invalid(format!("the file has nothing at \"{step}\"")))?;
    }
    let items = found.as_array().ok_or_else(|| invalid("the rows must be a JSON list"))?;
    if items.len() > limits.rows {
        return Err(DataError::TooManyRows(limits.rows));
    }
    let mut names: Vec<&str> = Vec::new();
    let mut index: HashMap<&str, usize> = HashMap::new();
    for (n, item) in items.iter().enumerate() {
        let object = item
            .as_object()
            .ok_or_else(|| invalid(format!("row {} is not an object with named values", n + 1)))?;
        for key in object.keys() {
            index.entry(key).or_insert_with(|| {
                names.push(key);
                names.len() - 1
            });
        }
        check_size(names.len(), items.len())?;
    }
    let mut rows = Vec::with_capacity(items.len());
    for (n, item) in items.iter().enumerate() {
        let mut row = vec![Value::Null; names.len()];
        for (key, value) in item.as_object().into_iter().flatten() {
            row[index[key.as_str()]] = match value {
                nested @ (Json::Array(_) | Json::Object(_)) => {
                    Value::Text(nested.to_string().into())
                }
                simple => Value::from_json(simple)
                    .map_err(|m| invalid(format!("row {}, \"{key}\": {m}", n + 1)))?,
            };
        }
        rows.push(row);
    }
    let columns = names.into_iter().map(|n| (n.to_owned(), None)).collect();
    DataTable::inferred(columns, rows).map_err(DataError::Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use reporter_engine::model::DataType::*;

    fn types(table: &DataTable) -> Vec<(&str, reporter_engine::model::DataType)> {
        table.columns().iter().map(|c| (c.name.as_str(), c.data_type)).collect()
    }

    #[test]
    fn csv_types_and_shapes() {
        let text = "\u{feff}id;zip;price;day;ok;id;\n1;01234;1.50;2026-01-31;true;x;\n2;5;;2026-02-01;FALSE;\"a;b\"\n";
        let table = csv(text.as_bytes(), Limits::default()).unwrap();
        assert_eq!(
            types(&table),
            [
                ("id", Integer),
                ("zip", Text),
                ("price", Decimal),
                ("day", Date),
                ("ok", Boolean),
                ("id (2)", Text),
                ("Column 7", Text)
            ]
        );
        assert_eq!(table.get(0, "price").unwrap().to_plain_text(), "1.50");
        assert_eq!(table.get(1, "price"), Some(&Value::Null));
        assert_eq!(table.get(1, "id (2)"), Some(&Value::Text("a;b".into())));

        assert!(csv(b"a\n\xff", Limits::default()).unwrap_err().to_string().contains("UTF-8"));
        assert!(csv(b"a\n1,2", Limits::default()).is_err());
        let few = Limits { rows: 1, ..Default::default() };
        assert!(matches!(csv(b"a\n1\n2", few), Err(DataError::TooManyRows(1))));
    }

    /// Each of these is a small file that would fill the memory of a server.
    #[test]
    fn small_files_that_unfold() {
        let limits = Limits::default();
        let columns = |n: usize| ",".repeat(n - 1) + "\n";
        let wide = csv((columns(100_000) + "a\n").as_bytes(), limits).unwrap_err();
        assert!(wide.to_string().contains("up to 2000"), "{wide}");
        let long = [columns(2000), "a\n".repeat(5001)].concat();
        assert!(matches!(csv(long.as_bytes(), limits), Err(DataError::TooLarge)));

        let names = |rows: usize, each: usize| {
            let row = |r| (0..each).map(move |i| format!("\"k{}\":1", r * each + i));
            let row = |r| format!("{{{}}}", row(r).collect::<Vec<_>>().join(","));
            format!("[{}]", (0..rows).map(row).collect::<Vec<_>>().join(","))
        };
        assert!(json(names(50_000, 1).as_bytes(), None, limits).is_err());
        assert!(json(names(1, 2001).as_bytes(), None, limits).is_err());
        assert_eq!(json(names(10, 20).as_bytes(), None, limits).unwrap().columns().len(), 200);
    }

    /// A workbook with one sheet, whose rows are these.
    fn workbook(rows: &str) -> Vec<u8> {
        use std::io::Write;
        const HEAD: &str = "http://schemas.openxmlformats.org";
        let links = |kind: &str, target: &str| {
            format!(
                r#"<Relationships xmlns="{HEAD}/package/2006/relationships"><Relationship Id="r1" Type="{HEAD}/officeDocument/2006/relationships/{kind}" Target="{target}"/></Relationships>"#
            )
        };
        let main = format!("{HEAD}/spreadsheetml/2006/main");
        let files = [
            ("_rels/.rels", links("officeDocument", "xl/workbook.xml")),
            ("xl/_rels/workbook.xml.rels", links("worksheet", "worksheets/sheet1.xml")),
            (
                "xl/workbook.xml",
                format!(
                    r#"<workbook xmlns="{main}" xmlns:r="{HEAD}/officeDocument/2006/relationships"><sheets><sheet name="S" sheetId="1" r:id="r1"/></sheets></workbook>"#
                ),
            ),
            (
                "xl/worksheets/sheet1.xml",
                format!(r#"<worksheet xmlns="{main}"><sheetData>{rows}</sheetData></worksheet>"#),
            ),
        ];
        let mut book = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, content) in files {
            book.start_file(name, stored).unwrap();
            book.write_all(content.as_bytes()).unwrap();
        }
        book.finish().unwrap().into_inner()
    }

    #[test]
    fn excel_cells_far_apart() {
        let limits = Limits::default();
        let row = |n: u32, cells: &[(&str, &str)]| {
            let cell = |(column, value): &(&str, &str)| {
                format!(r#"<c r="{column}{n}" t="str"><v>{value}</v></c>"#)
            };
            format!(r#"<row r="{n}">{}</row>"#, cells.iter().map(cell).collect::<String>())
        };
        // Neither the empty rows nor the empty columns before the data count.
        let rows = [
            row(3, &[("C", "name"), ("E", "city")]),
            row(5, &[("C", "Anna"), ("D", "x")]),
            row(1_000_000, &[("E", "Bonn")]),
        ]
        .concat();
        let table = xlsx(&workbook(&rows), None, limits).unwrap();
        assert_eq!(types(&table), [("name", Text), ("Column 2", Text), ("city", Text)]);
        let text = |t: &str| Value::Text(t.into());
        assert_eq!(table.rows()[0], [text("Anna"), text("x"), Value::Null]);
        assert_eq!(table.rows()[1], [Value::Null, Value::Null, text("Bonn")]);

        let far = [row(1, &[("A", "a")]), row(6000, &[("XFD", "b")])].concat();
        let error = xlsx(&workbook(&far), None, limits).unwrap_err();
        assert!(error.to_string().contains("16384 columns"), "{error}");
        let few = Limits { rows: 1, ..limits };
        assert!(matches!(xlsx(&workbook(&rows), None, few), Err(DataError::TooManyRows(1))));
        assert!(xlsx(&workbook(""), None, limits).unwrap().columns().is_empty());
    }

    #[test]
    fn json_rows() {
        let text = br#"{"data": {"items": [{"a": 1, "b": "x"}, {"b": 2.5, "c": [1]}]}}"#;
        let table = json(text, Some("data.items"), Limits::default()).unwrap();
        assert_eq!(types(&table), [("a", Integer), ("b", Text), ("c", Text)]);
        assert_eq!(
            table.rows()[1],
            [Value::Null, Value::Text("2.5".into()), Value::Text("[1]".into())]
        );
        assert!(json(text, Some("nope"), Limits::default()).is_err());
        assert!(json(text, None, Limits::default()).unwrap_err().to_string().contains("list"));
    }
}
