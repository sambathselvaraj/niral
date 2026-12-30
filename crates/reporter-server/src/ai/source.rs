//! Reports as text that an AI model can read and change.

use crate::error::{ApiError, ApiResult};
use reporter_engine::model::{Report, SCHEMA_VERSION};
use reporter_engine::script::{read_definition, write, write_definition};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

/// How a report is written down.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// JSON, which drag and drop can go on with.
    Definition,
    /// A script that makes the whole report.
    Script,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Definition => "definition",
            Format::Script => "script",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    old_text: String,
    new_text: String,
}

/// The text that makes a report. Pictures inside it are shortened.
pub fn show(report: &Report) -> (Format, String) {
    match &report.design {
        Some(design) => (Format::Script, shorten(design)),
        None => (Format::Definition, shorten(&write_definition(report))),
    }
}

/// The script that makes the same report, whichever way it is written.
pub fn as_script(report: &Report) -> String {
    shorten(&write(report))
}

/// The report that a text makes. `base` has the pictures that were shortened.
pub fn read(
    format: Format,
    name: Option<&str>,
    text: &str,
    base: Option<&Report>,
) -> ApiResult<Report> {
    let text = restore(text, base)?;
    let mut report = match format {
        Format::Definition => {
            let report = read_definition(&text)
                .map_err(|e| ApiError::Invalid(format!("the definition is not valid: {e}")))?;
            if report.design.is_some() {
                return Err(ApiError::Invalid(
                    "a definition has no \"design\"; to write a script, use the format \"script\""
                        .into(),
                ));
            }
            report
        }
        Format::Script => {
            let name = name.or(base.map(|b| b.name.as_str()));
            let name = name.ok_or_else(|| ApiError::Invalid("the report needs a name".into()))?;
            let mut report = blank(name)?;
            report.design = Some(text);
            report
        }
    };
    if let Some(name) = name {
        report.name = name.to_owned();
    }
    Ok(report)
}

fn blank(name: &str) -> ApiResult<Report> {
    let blank = serde_json::json!({
        "schema_version": SCHEMA_VERSION, "name": name, "body": {}
    });
    serde_json::from_value(blank).map_err(|e| ApiError::Internal(e.to_string()))
}

/// Replaces parts of a text. Each must be found exactly once, so that nothing else changes.
pub fn edit(text: &str, edits: &[Edit]) -> ApiResult<String> {
    let mut text = text.to_owned();
    for (i, Edit { old_text, new_text }) in edits.iter().enumerate() {
        let refuse = |why: &str| {
            let count = if edits.len() > 1 { format!("edit {}: ", i + 1) } else { String::new() };
            Err(ApiError::Invalid(format!("{count}{why}; nothing was changed")))
        };
        if old_text.is_empty() {
            return refuse("old_text is empty");
        }
        match text.matches(old_text.as_str()).count() {
            0 => return refuse("old_text is not in the report; read it again and copy it exactly"),
            1 => text = text.replacen(old_text.as_str(), new_text, 1),
            n => return refuse(&format!("old_text is there {n} times; include more around it")),
        }
    }
    Ok(text)
}

/// Pictures longer than this are of no use to a model.
const LONGEST_PICTURE: usize = 300;
const PICTURE: &str = "data:image/";
const KEPT: &str = "data:image/kept-";

/// The pictures written into a text, as `data:` addresses.
fn pictures(text: &str) -> impl Iterator<Item = &str> {
    text.match_indices(PICTURE).map(|(at, _)| {
        let rest = &text[at..];
        let part = |c: char| c.is_ascii_alphanumeric() || "+/=;:,.-_%".contains(c);
        &rest[..rest.find(|c| !part(c)).unwrap_or(rest.len())]
    })
}

fn stand_in(picture: &str) -> String {
    let hash = Sha256::digest(picture.as_bytes());
    let hash: String = hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("{KEPT}{hash}")
}

fn shorten(text: &str) -> String {
    let long: Vec<&str> = pictures(text).filter(|p| p.len() > LONGEST_PICTURE).collect();
    long.into_iter().fold(text.to_owned(), |text, p| text.replace(p, &stand_in(p)))
}

fn restore(text: &str, base: Option<&Report>) -> ApiResult<String> {
    let wanted: Vec<&str> = pictures(text).filter(|p| p.starts_with(KEPT)).collect();
    if wanted.is_empty() {
        return Ok(text.to_owned());
    }
    let base = base.map(|b| b.design.clone().unwrap_or_else(|| write_definition(b)));
    let base = base.unwrap_or_default();
    let known: HashMap<String, &str> = pictures(&base).map(|p| (stand_in(p), p)).collect();
    wanted.into_iter().try_fold(text.to_owned(), |text, short| match known.get(short) {
        Some(picture) => Ok(text.replace(short, picture)),
        None => Err(ApiError::Invalid(format!("this report has no picture {short}"))),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn picture_report() -> (Report, String) {
        let picture = format!("data:image/png;base64,{}==", "iVBORw0KGgo+/".repeat(100));
        let report = json!({"schema_version": 1, "name": "Logo", "body": {"items": [
            {"name": "a", "type": "image", "width": 1, "height": 1, "source": picture},
            {"name": "b", "type": "image", "width": 1, "height": 1, "source": picture}
        ]}});
        (serde_json::from_value(report).unwrap(), picture)
    }

    #[test]
    fn pictures_are_shortened_and_come_back() {
        let (report, picture) = picture_report();
        let (format, text) = show(&report);
        assert_eq!(format, Format::Definition);
        assert!(text.len() < 900 && !text.contains("iVBOR"), "{text}");
        assert_eq!(read(format, None, &text, Some(&report)).unwrap(), report);
        // Also into a script, and never from another report.
        let made = read(Format::Script, None, &as_script(&report), Some(&report)).unwrap();
        assert_eq!(made.design.unwrap().matches(&picture).count(), 2);
        let refused = read(format, None, &text, None).unwrap_err().to_string();
        assert!(refused.contains("no picture data:image/kept-"), "{refused}");
    }

    #[test]
    fn edits_change_one_place() {
        let edits = |all: &[(&str, &str)]| -> Vec<Edit> {
            let edit =
                |(a, b): &(&str, &str)| Edit { old_text: (*a).into(), new_text: (*b).into() };
            all.iter().map(edit).collect()
        };
        let text = "one two two";
        assert_eq!(edit(text, &edits(&[("one", "1"), ("1 two", "$1")])).unwrap(), "$1 two");
        for (bad, why) in [
            (vec![("two", "2")], "there 2 times"),
            (vec![("one", "1"), ("three", "3")], "edit 2: old_text is not in"),
            (vec![("", "x")], "empty"),
        ] {
            let message = edit(text, &edits(&bad)).unwrap_err().to_string();
            assert!(message.contains(why), "{message}");
        }
    }

    #[test]
    fn names() {
        let report = |format, name, text: &str| read(format, name, text, None);
        let text = r#"{"schema_version": 1, "name": "A", "body": {}}"#;
        assert_eq!(report(Format::Definition, None, text).unwrap().name, "A");
        assert_eq!(report(Format::Definition, Some("B"), text).unwrap().name, "B");
        assert_eq!(report(Format::Script, Some("B"), "").unwrap().name, "B");
        assert!(report(Format::Script, None, "").is_err());
        let design = r#"{"schema_version": 1, "name": "A", "body": {}, "design": ""}"#;
        assert!(report(Format::Definition, None, design).is_err());
    }
}
