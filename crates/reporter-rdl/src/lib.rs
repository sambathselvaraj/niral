//! Turns SQL Server Reporting Services reports (`.rdl`) into Niral reports. Does no I/O.
//!
//! What cannot be converted is never left out quietly. It becomes a [`Note`], and where the
//! report would otherwise show wrong data, it does not run until someone has seen to it.

mod convert;
mod names;
mod report;
mod sql;
mod sweep;
mod tablix;
#[cfg(test)]
mod tests;
mod vb;
mod xml;

use reporter_engine::model::Report;
use std::borrow::Cow;
use std::collections::HashMap;

#[derive(Debug, serde::Serialize)]
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
pub struct Imported {
    /// Its queries have no connection yet: see `data_sources`.
    pub report: Report,
    pub data_sources: Vec<DataSource>,
    /// The files of shared datasets that the report uses and that were not given.
    pub missing: Vec<String>,
    /// The ones to act on come first.
    pub notes: Vec<Note>,
}

/// A connection the report expects. Whatever the file says about how to connect is not here,
/// because it can hold a password.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
pub struct DataSource {
    pub name: String,
    /// Such as `SQL` or `ORACLE`. Empty if the file does not say.
    pub provider: String,
    pub datasets: Vec<String>,
}

/// Something that is different from the original.
#[derive(Debug, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
pub struct Note {
    /// The report is wrong or incomplete until this is done.
    pub must_fix: bool,
    /// The components, datasets or parameters concerned. Empty for the report as a whole.
    pub items: Vec<String>,
    pub message: String,
    /// What the file had there.
    pub original: Option<String>,
}

/// How deep elements may be nested. A table in a rectangle needs about 30.
const MAX_DEPTH: usize = 400;

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("the file could not be read: {0}")]
    Xml(String),
    #[error("the elements of the file are nested too deeply")]
    TooDeep,
    #[error("this is not a report from SQL Server Reporting Services")]
    NotAReport,
    #[error("{0}.rsd is not a shared dataset from SQL Server Reporting Services")]
    NotADataset(String),
    #[error("{0}.rsd: {1}")]
    InDataset(String, Box<ImportError>),
    #[error(
        "this report is in the format of SQL Server 2005 or earlier; open it in Report Builder, \
         save it, and import the saved file"
    )]
    TooOld,
}

/// The text of a file in UTF-8 or UTF-16.
fn decode(file: &[u8]) -> Result<Cow<'_, str>, ImportError> {
    let wide = |read: fn([u8; 2]) -> u16| {
        let units: Vec<_> = file.as_chunks::<2>().0.iter().map(|pair| read(*pair)).collect();
        String::from_utf16(&units).map(Cow::Owned).ok()
    };
    match file {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        _ => str::from_utf8(file).map(Cow::Borrowed).ok(),
    }
    .ok_or_else(|| ImportError::Xml("its text is neither UTF-8 nor UTF-16".into()))
}

/// A shared dataset (`.rsd`), which reports refer to by the name of its file.
pub struct SharedDataset {
    /// Without `.rsd`.
    pub name: String,
    pub file: Vec<u8>,
}

/// The names of the reports that one shows inside itself. None if the file cannot be read.
pub fn inner_reports(file: &[u8]) -> Vec<String> {
    let Ok(rdl) = decode(file) else { return Vec::new() };
    let Ok(document) = parse(&rdl) else { return Vec::new() };
    let all = document.descendants().filter(|n| n.tag_name().name() == "Subreport");
    all.filter_map(report::inner_name).map(str::to_owned).collect()
}

/// `name` is what to call the report, as the file does not say. The shared datasets that it uses
/// become its own.
pub fn import(file: &[u8], name: &str, shared: &[SharedDataset]) -> Result<Imported, ImportError> {
    import_with(file, name, shared, &HashMap::new())
}

/// `reports` has the ids of those that can be shown inside this one, by their names in lower case.
pub fn import_with(
    file: &[u8],
    name: &str,
    shared: &[SharedDataset],
    reports: &HashMap<String, String>,
) -> Result<Imported, ImportError> {
    let rdl = decode(file)?;
    let document = parse(&rdl)?;
    let root = document.root_element();
    let namespace = root.tag_name().namespace().unwrap_or_default().to_ascii_lowercase();
    if root.tag_name().name() != "Report" || !namespace.contains("/reporting/") {
        return Err(ImportError::NotAReport);
    }
    let year = namespace.split('/').find_map(|part| part.parse::<u32>().ok());
    if year.is_some_and(|y| y < 2008) {
        return Err(ImportError::TooOld);
    }

    let wrong = |s: &SharedDataset, e| ImportError::InDataset(s.name.clone(), Box::new(e));
    let mut texts = Vec::with_capacity(shared.len());
    for s in shared {
        texts.push(decode(&s.file).map_err(|e| wrong(s, e))?);
    }
    let mut documents = Vec::with_capacity(shared.len());
    for (s, text) in shared.iter().zip(&texts) {
        let document = parse(text).map_err(|e| wrong(s, e))?;
        if document.root_element().tag_name().name() != "SharedDataSet" {
            return Err(ImportError::NotADataset(s.name.clone()));
        }
        documents.push((s.name.as_str(), document));
    }
    let shared = documents.iter().map(|(name, d)| (*name, d.root_element())).collect();
    Ok(report::import(root, name, shared, reports))
}

fn parse(text: &str) -> Result<roxmltree::Document<'_>, ImportError> {
    let text = text.trim_start_matches('\u{feff}');
    // Document types, and with them entities, are refused by default.
    let document = roxmltree::Document::parse(text).map_err(|e| ImportError::Xml(e.to_string()))?;
    let root = document.root_element();
    // The rest follows nested elements by recursion.
    let mut next = Some(root);
    let mut depth = 0;
    while let Some(node) = next {
        depth += 1;
        if depth > MAX_DEPTH {
            return Err(ImportError::TooDeep);
        }
        next = node.first_child();
        let mut at = node;
        while next.is_none() && at != root {
            next = at.next_sibling();
            depth -= 1;
            if next.is_none() {
                let Some(parent) = at.parent() else { break };
                at = parent;
            }
        }
    }
    Ok(document)
}
