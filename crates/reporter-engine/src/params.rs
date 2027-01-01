//! Turns what a person entered into typed parameter values.

use crate::expr::{Context, DataSets, EvalError};
use crate::model::{DataType, Options, Parameter, Report};
use crate::value::Value;
use crate::{ParamValue, Person, Problem, start};
use chrono::{DateTime, Utc};
use serde_json::Value as Json;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Checks supplied values against the report's parameters and fills in defaults.
/// Values limited to a dataset's rows are checked by the caller, which has the data.
pub fn resolve(
    report: &Report,
    supplied: &BTreeMap<String, Json>,
    user: &Person,
    run_at: DateTime<Utc>,
) -> Result<BTreeMap<String, ParamValue>, Vec<Problem>> {
    let control = Arc::new(crate::Control::with_deadline(
        std::time::Instant::now() + std::time::Duration::from_secs(5),
    ));
    let (mut scripts, _) = start(report, BTreeMap::new(), user.clone(), run_at, control)?;
    let context = Context::new(Arc::new(DataSets::default()), None);

    let mut problems = Vec::new();
    let mut out = BTreeMap::new();
    let mut problem = |name: &str, message: String| {
        problems.push(Problem { component: name.into(), message, line: 0, column: 0 });
    };
    for name in supplied.keys() {
        if !report.parameters.iter().any(|p| p.name == *name) {
            problem(name, "the report has no parameter with this name".into());
        }
    }
    for p in &report.parameters {
        let given = supplied.get(&p.name).filter(|v| !is_blank(v));
        let value = match given.or(p.default.as_ref()) {
            Some(Json::String(s)) if given.is_none() && s.starts_with('=') => {
                let result = scripts
                    .compile(&s[1..], false)
                    .map_err(EvalError::from)
                    .and_then(|e| scripts.eval_many(&e, &context));
                match result {
                    Ok(value) => value,
                    Err(e) => {
                        problem(&p.name, format!("default: {e}"));
                        continue;
                    }
                }
            }
            Some(json) => match from_json(json) {
                Ok(value) => value,
                Err(message) => {
                    problem(&p.name, message);
                    continue;
                }
            },
            None => ParamValue::One(Value::Null),
        };
        match typed(p, value) {
            Ok(value) => {
                out.insert(p.name.clone(), value);
            }
            Err(message) => problem(&p.name, message),
        }
    }
    if problems.is_empty() { Ok(out) } else { Err(problems) }
}

/// Whether a value counts as none, so that the default takes its place.
pub fn is_blank(json: &Json) -> bool {
    match json {
        Json::Null => true,
        Json::String(s) => s.is_empty(),
        Json::Array(items) => items.is_empty(),
        _ => false,
    }
}

fn from_json(json: &Json) -> Result<ParamValue, String> {
    Ok(match json {
        Json::Array(items) => {
            ParamValue::Many(items.iter().map(Value::from_json).collect::<Result<_, _>>()?)
        }
        one => ParamValue::One(Value::from_json(one)?),
    })
}

fn typed(p: &Parameter, value: ParamValue) -> Result<ParamValue, String> {
    let convert = |value: Value| {
        let converted = value.convert(p.data_type).ok_or_else(|| {
            let kind = match p.data_type {
                DataType::Text => "text",
                DataType::Integer => "a whole number",
                DataType::Decimal => "a number",
                DataType::Boolean => "yes or no",
                DataType::Date => "a date such as 2026-01-31",
                DataType::DateTime => "a date and time such as 2026-01-31 09:00",
            };
            format!("\"{}\" is not {kind}", value.to_plain_text())
        })?;
        if let Some(Options::List { items }) = &p.options {
            let listed = |json| Value::from_json(json).ok()?.convert(p.data_type);
            let known = items.iter().any(|i| listed(&i.value).as_ref() == Some(&converted));
            if !known && !converted.is_null() {
                return Err(format!("\"{}\" is not one of the choices", converted.to_plain_text()));
            }
        }
        Ok(converted)
    };
    let missing = Err(match p.hidden {
        true => "it has no value, and only people who can change the report can give it one".into(),
        false => "a value is needed".to_owned(),
    });
    if p.multi {
        let values = match value {
            ParamValue::One(Value::Null) => Vec::new(),
            ParamValue::One(value) => vec![value],
            ParamValue::Many(values) => values,
        };
        let values: Vec<_> = values.into_iter().map(convert).collect::<Result<_, _>>()?;
        return if p.required && values.is_empty() {
            missing
        } else {
            Ok(ParamValue::Many(values))
        };
    }
    match value {
        ParamValue::Many(_) => Err("only one value is allowed".into()),
        ParamValue::One(value) => match convert(value)? {
            Value::Null if p.required => missing,
            value => Ok(ParamValue::One(value)),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(parameters: Json, supplied: Json) -> Result<BTreeMap<String, ParamValue>, Vec<String>> {
        let report = serde_json::from_value(json!({
            "schema_version": 1, "name": "R", "parameters": parameters, "body": {}
        }))
        .unwrap();
        let supplied = serde_json::from_value(supplied).unwrap();
        resolve(&report, &supplied, &Person::default(), "2026-03-05T09:00:00Z".parse().unwrap())
            .map_err(|p| p.into_iter().map(|p| format!("{}: {}", p.component, p.message)).collect())
    }

    #[test]
    fn types_and_defaults() {
        let got = run(
            json!([
                {"name": "year", "type": "integer", "required": true},
                {"name": "from", "type": "date", "default": "=add_days(today(), -4)"},
                {"name": "rate", "type": "decimal", "default": 1.5},
                {"name": "ids", "type": "integer", "multi": true, "default": [1, 2]},
                {"name": "note", "type": "text"}
            ]),
            json!({"year": "2026", "ids": ["7"]}),
        )
        .unwrap();
        let date = chrono::NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
        assert_eq!(got["year"], ParamValue::One(Value::Int(2026)));
        assert_eq!(got["from"], ParamValue::One(Value::Date(date)));
        assert_eq!(got["rate"], ParamValue::One(Value::Decimal("1.5".parse().unwrap())));
        assert_eq!(got["ids"], ParamValue::Many(vec![Value::Int(7)]));
        assert_eq!(got["note"], ParamValue::One(Value::Null));
    }

    #[test]
    fn reports_every_mistake() {
        let errors = run(
            json!([
                {"name": "year", "type": "integer", "required": true},
                {"name": "day", "type": "date"},
                {"name": "size", "type": "text", "options": {"from": "list", "items": [
                    {"value": "s", "label": "Small"}]}},
                {"name": "one", "type": "integer"}
            ]),
            json!({"day": "yesterday", "size": "xl", "one": [1, 2], "extra": 1}),
        )
        .unwrap_err();
        assert_eq!(
            errors,
            [
                "extra: the report has no parameter with this name",
                "year: a value is needed",
                "day: \"yesterday\" is not a date such as 2026-01-31",
                "size: \"xl\" is not one of the choices",
                "one: only one value is allowed",
            ]
        );
    }
}
