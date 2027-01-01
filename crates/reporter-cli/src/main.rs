//! Renders a report from files, without a server.

use reporter_engine::model::Report;
use reporter_engine::text::Fonts;
use reporter_engine::value::DataTable;
use reporter_engine::{Input, ParamValue, RenderError};
use reporter_rdl::SharedDataset;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

const USAGE: &str = "usage: reporter-cli import <report.rdl> <report.json> [<shared.rsd>…]
       reporter-cli <report.json> <data.json> <out.pdf|out.xlsx|out.csv> \
[--param name=json]... [--run-at 2026-01-31T09:00:00Z]

import turns a report of SQL Server Reporting Services into one for Niral, with the shared
datasets it uses.

data.json maps each dataset name to {\"columns\": [{\"name\", \"type\"}], \"rows\": [[...]]}.
Images are looked up by file name next to the report.";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

fn param(text: &str) -> Result<(String, ParamValue), String> {
    let (name, json) = text.split_once('=').ok_or("--param needs name=value")?;
    let json = serde_json::from_str(json).unwrap_or_else(|_| json.into());
    let value = match &json {
        serde_json::Value::Array(items) => ParamValue::Many(
            items.iter().map(reporter_engine::value::Value::from_json).collect::<Result<_, _>>()?,
        ),
        one => ParamValue::One(reporter_engine::value::Value::from_json(one)?),
    };
    Ok((name.to_owned(), value))
}

/// Writes the converted report and prints what is different from the original.
fn import(from: &Path, to: &Path, shared: &[String]) -> Result<(), String> {
    let read = |path: &Path| {
        let file = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let name = path.file_stem().and_then(|n| n.to_str()).unwrap_or("Report");
        Ok::<_, String>((name.to_owned(), file))
    };
    let (name, file) = read(from)?;
    let shared: Vec<_> = shared
        .iter()
        .map(|path| read(Path::new(path)).map(|(name, file)| SharedDataset { name, file }))
        .collect::<Result<_, _>>()?;
    let imported = reporter_rdl::import(&file, &name, &shared).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(&imported.report).map_err(|e| e.to_string())?;
    std::fs::write(to, json).map_err(|e| format!("{}: {e}", to.display()))?;
    for note in &imported.notes {
        let kind = if note.must_fix { "to do" } else { "check" };
        println!(
            "{kind}: {}{}",
            note.items.join(", "),
            if note.items.is_empty() { "" } else { ": " }
        );
        println!("    {}", note.message);
        if let Some(original) = &note.original {
            println!("    In SSRS: {original}");
        }
    }
    Ok(())
}

fn run() -> Result<(), String> {
    let given: Vec<String> = std::env::args().skip(1).collect();
    if let [command, from, to, shared @ ..] = &given[..]
        && command == "import"
    {
        return import(Path::new(from), Path::new(to), shared);
    }
    let mut paths = Vec::new();
    let mut params = BTreeMap::new();
    let mut run_at = chrono::Utc::now();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--param" => params.extend([param(&args.next().ok_or(USAGE)?)?]),
            "--run-at" => {
                let text = args.next().ok_or(USAGE)?;
                run_at = text.parse().map_err(|_| format!("\"{text}\" is not a UTC time"))?;
            }
            flag if flag.starts_with("--") => return Err(USAGE.into()),
            path => paths.push(PathBuf::from(path)),
        }
    }
    let [report_path, data_path, out] = &paths[..] else { return Err(USAGE.into()) };

    let report: Report = read_json(report_path)?;
    let raw: HashMap<String, serde_json::Value> = read_json(data_path)?;
    let mut data = HashMap::new();
    for (name, json) in raw {
        let table = DataTable::from_json(&json).map_err(|e| format!("dataset {name}: {e}"))?;
        data.insert(name, table);
    }
    let input = Input {
        data,
        params,
        assets: images_beside(report_path),
        fonts: &Fonts::bundled(),
        user: Default::default(),
        run_at,
        control: Arc::default(),
        library: None,
    };
    let kind = out.extension().and_then(|e| e.to_str()).unwrap_or("pdf");
    let result = if matches!(kind, "xlsx" | "csv") {
        reporter_engine::export(&report, input, kind == "csv")
            .map(|e| (e.bytes, e.warnings, format!("{} row(s)", e.rows)))
    } else {
        reporter_engine::render(&report, input)
            .map(|r| (r.pdf, r.warnings, format!("{} page(s)", r.pages)))
    };
    let (bytes, warnings, size) = result.map_err(|e| match e {
        RenderError::Invalid(problems) => {
            let lines = problems.iter().map(|p| format!("{}: {}", p.component, p.message));
            lines.collect::<Vec<_>>().join("\n")
        }
        other => other.to_string(),
    })?;
    for w in &warnings {
        eprintln!("warning: {}: {} (x{})", w.component, w.message, w.count);
    }
    std::fs::write(out, &bytes).map_err(|e| format!("{}: {e}", out.display()))?;
    println!("{size} written to {}", out.display());
    Ok(())
}

fn images_beside(report: &Path) -> HashMap<String, Arc<Vec<u8>>> {
    let folder = report.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter(|e| {
            let path = e.path();
            let extension = path.extension().and_then(|e| e.to_str());
            matches!(extension, Some("png" | "jpg" | "jpeg"))
        })
        .filter_map(|e| {
            Some((e.file_name().into_string().ok()?, Arc::new(std::fs::read(e.path()).ok()?)))
        })
        .collect()
}
