//! Milestone check: renders fixtures/grouped.json with many rows. Run in release mode:
//! `/usr/bin/time -v cargo run --release -p reporter-engine --example large_table -- 50000`
//! Add `xlsx` or `csv` to measure an export instead of a PDF.

use reporter_engine::model::{DataType, Report};
use reporter_engine::text::Fonts;
use reporter_engine::value::{Column, DataTable, Value};
use reporter_engine::{Input, layout, pdf};
use std::collections::HashMap;
use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let rows: i64 = std::env::args().nth(1).map_or(Ok(50_000), |a| a.parse())?;
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/grouped.json");
    let report: Report = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let columns = [
        ("region", DataType::Text),
        ("sold", DataType::Date),
        ("product", DataType::Text),
        ("qty", DataType::Integer),
        ("price", DataType::Decimal),
    ]
    .map(|(name, data_type)| Column { name: name.into(), data_type });
    let day = chrono::NaiveDate::from_ymd_opt(2020, 1, 1).ok_or("date")?;
    // Mostly distinct values, so that the text cache cannot flatter the result.
    let data = (0..rows)
        .map(|i| {
            vec![
                Value::Text(format!("Region {:03}", i * 7919 % 200).into()),
                Value::Date(day + chrono::Days::new((i * 31 % 2000) as u64)),
                Value::Text(format!("Product {}", i * 104_729 % 100_003).into()),
                Value::Int(i % 50 + 1),
                Value::Decimal(rust_decimal::Decimal::new(i * 7307 % 100_000, 2)),
            ]
        })
        .collect();
    let fonts = Fonts::bundled();
    let input = Input {
        data: HashMap::from([("Sales".into(), DataTable::new(columns.into(), data)?)]),
        params: Default::default(),
        assets: HashMap::new(),
        fonts: &fonts,
        user: Default::default(),
        run_at: chrono::DateTime::UNIX_EPOCH,
        control: Default::default(),
        library: None,
    };

    let started = Instant::now();
    if let Some(format) = std::env::args().nth(2) {
        let exported = reporter_engine::export(&report, input, format == "csv")?;
        println!(
            "{rows} rows, {} written, {} warnings, {:.1} MB of {format}: {:.2?}",
            exported.rows,
            exported.warnings.len(),
            exported.bytes.len() as f64 / 1e6,
            started.elapsed()
        );
        return Ok(());
    }
    let (list, warnings) = layout(&report, input)?;
    let laid_out = started.elapsed();
    let info = pdf::Info { title: "Large", language: "en-US", created: Default::default() };
    let bytes = pdf::write(&list, &info)?;
    println!(
        "{rows} rows, {} pages, {} warnings, {:.1} MB: layout {:.2?}, PDF {:.2?}, total {:.2?}",
        list.pages.len(),
        warnings.len(),
        bytes.len() as f64 / 1e6,
        laid_out,
        started.elapsed() - laid_out,
        started.elapsed()
    );
    Ok(())
}
