//! Scripts that make a whole report. The top level declares its settings, parameters and
//! datasets, and `layout` puts components on the page whenever the report runs. Both use the
//! property names of the saved definition, so a script can do whatever the designer can.

mod convert;
mod placeholder;
mod rows;
mod run;
mod write;

pub use convert::read_definition;
pub(crate) use run::{COMPONENT, build, check, declare, plain};
pub use write::{write, write_definition};

use crate::expr::{failure, to_value};
use crate::model::{Item, LocaleSettings, PageSetup, Report, SCHEMA_VERSION, Section};
use convert::{Formula, from_json, item_json, plain_json, quoted, read, read_item, read_parameter};
use rhai::{Dynamic, Engine, EvalAltResult, Map};
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::{Decimal, RoundingStrategy};
use serde_json::Value as Json;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// What the top level calls the report. `layout` gets it as its first argument.
pub(crate) const REPORT: &str = "report";

/// Positioning each component looks at all others, so there has to be an end.
pub const MAX_COMPONENTS: usize = 10_000;

type Fallible<T> = Result<T, Box<EvalAltResult>>;

/// Which part of the script is running.
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Declare,
    Layout,
}

struct Draft {
    report: Report,
    phase: Phase,
    names: Names,
}

/// Gives components without a name one of their own.
#[derive(Default)]
struct Names {
    taken: HashSet<String>,
    last: HashMap<&'static str, usize>,
    components: usize,
}

impl Names {
    fn add(&mut self, component: &mut serde_json::Map<String, Json>) -> Fallible<()> {
        self.components += 1;
        if self.components > MAX_COMPONENTS {
            return Err(failure(format!("a report can have at most {MAX_COMPONENTS} components")));
        }
        if let Some(Json::String(name)) = component.get("name") {
            self.taken.insert(name.clone());
            return Ok(());
        }
        let base = match component.get("type").and_then(Json::as_str) {
            Some("text") => "Text",
            Some("line") => "Line",
            Some("rectangle") => "Rectangle",
            Some("image") => "Image",
            Some("barcode") => "Barcode",
            Some("chart") => "Chart",
            Some("tablix") => "Table",
            Some("subreport") => "Subreport",
            _ => "Component",
        };
        let last = self.last.entry(base).or_default();
        let name = loop {
            *last += 1;
            let name = format!("{base} {last}");
            if self.taken.insert(name.clone()) {
                break name;
            }
        };
        component.insert("name".into(), name.into());
        Ok(())
    }
}

/// The report being made. Copies in the script all mean the same one.
#[derive(Clone)]
struct Handle(Arc<Mutex<Draft>>);

#[derive(Clone, Copy)]
enum Part {
    Header,
    Body,
    Footer,
}

#[derive(Clone)]
struct SectionHandle(Handle, Part);

impl Handle {
    fn new(report: Report, phase: Phase) -> Self {
        Handle(Arc::new(Mutex::new(Draft { report, phase, names: Names::default() })))
    }

    fn lock(&self) -> MutexGuard<'_, Draft> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The server checks what a script declares before anybody runs it. Nothing may be added
    /// later, when parameters and data could have a say in it.
    fn declaring(&self, what: &str) -> Fallible<MutexGuard<'_, Draft>> {
        let draft = self.lock();
        if draft.phase == Phase::Declare {
            return Ok(draft);
        }
        Err(failure(format!("{what} can only be set outside of functions, at the top level")))
    }
}

impl SectionHandle {
    fn with<T>(&self, work: impl FnOnce(&mut Section, &mut Names) -> Fallible<T>) -> Fallible<T> {
        let mut draft = self.0.lock();
        if draft.phase == Phase::Declare {
            return Err(failure(
                "the page can only be filled inside fn layout(report, params, data)",
            ));
        }
        let Draft { report, names, .. } = &mut *draft;
        let section = match self.1 {
            Part::Header => &mut report.page_header,
            Part::Body => &mut report.body,
            Part::Footer => &mut report.page_footer,
        };
        work(section, names)
    }

    fn add(&mut self, component: Map) -> Fallible<()> {
        let mut json = item_json(component)?;
        self.with(|section, names| {
            name_components(&mut json, names)?;
            let item: Item = read_item(json)?;
            section.items.push(item);
            Ok(())
        })
    }
}

/// Names the component and everything inside it.
fn name_components(component: &mut Json, names: &mut Names) -> Fallible<()> {
    fn inside(json: &mut Json, names: &mut Names) -> Fallible<()> {
        match json {
            Json::Array(items) => items.iter_mut().try_for_each(|i| inside(i, names)),
            Json::Object(map) => map.iter_mut().try_for_each(|(key, value)| match value {
                Json::Array(items) if key == "items" => {
                    items.iter_mut().try_for_each(|i| name_components(i, names))
                }
                other => inside(other, names),
            }),
            _ => Ok(()),
        }
    }
    if let Json::Object(map) = component {
        names.add(map)?;
    }
    inside(component, names)
}

fn empty_report(name: &str) -> Report {
    Report {
        schema_version: SCHEMA_VERSION,
        name: name.into(),
        page: PageSetup::default(),
        locale: LocaleSettings::default(),
        parameters: Vec::new(),
        datasets: Vec::new(),
        script: String::new(),
        design: None,
        page_header: Section::default(),
        body: Section::default(),
        page_footer: Section::default(),
        trusted: Vec::new(),
    }
}

/// Every engine gets these, although only the scripts of whole reports are given a report.
/// That way a misspelled function is recognised in all of them by the same list.
pub(crate) fn register(engine: &mut Engine) {
    engine.register_fn("mm", |v: i64| -> Fallible<i64> {
        v.checked_mul(1000).ok_or_else(|| failure("the length is too large"))
    });
    engine.register_fn("mm", |v: Decimal| -> Fallible<i64> {
        v.checked_mul(Decimal::ONE_THOUSAND)
            .map(|um| um.round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero))
            .and_then(|um| um.to_i64())
            .ok_or_else(|| failure("the length is too large"))
    });
    engine.register_type_with_name::<Formula>("expression");
    engine.register_fn("expr", |source: &str| Formula(source.into()));
    engine.register_fn("quoted", |value: Dynamic| -> Fallible<String> {
        if let Some(items) = value.read_lock::<rhai::Array>() {
            let items = items.iter().map(|i| to_value(i.clone()).map(|v| quoted(&v)));
            let items = items.collect::<Result<Vec<_>, _>>().map_err(|e| failure(e.message))?;
            return Ok(format!("[{}]", items.join(", ")));
        }
        Ok(quoted(&to_value(value).map_err(|e| failure(e.message))?))
    });

    engine.register_type_with_name::<Handle>("report");
    engine.register_get("name", |r: &mut Handle| r.lock().report.name.clone());
    engine.register_get_set(
        "page",
        |r: &mut Handle| from_json(&r.lock().report.page),
        |r: &mut Handle, page: Map| -> Fallible<()> {
            let page = read(plain_json(page)?, "page")?;
            r.lock().report.page = page;
            Ok(())
        },
    );
    engine.register_get_set(
        "locale",
        |r: &mut Handle| from_json(&r.lock().report.locale),
        |r: &mut Handle, locale: Map| -> Fallible<()> {
            let locale = read(plain_json(locale)?, "locale")?;
            r.declaring("the locale")?.report.locale = locale;
            Ok(())
        },
    );
    engine.register_fn("add_parameter", |r: &mut Handle, parameter: Map| -> Fallible<()> {
        let parameter = read_parameter(plain_json(parameter)?)?;
        r.declaring("parameters")?.report.parameters.push(parameter);
        Ok(())
    });
    engine.register_fn("add_dataset", |r: &mut Handle, dataset: Map| -> Fallible<()> {
        let dataset = read(plain_json(dataset)?, "dataset")?;
        r.declaring("datasets")?.report.datasets.push(dataset);
        Ok(())
    });

    engine.register_type_with_name::<SectionHandle>("section");
    for (name, part) in
        [("page_header", Part::Header), ("body", Part::Body), ("page_footer", Part::Footer)]
    {
        engine.register_get(name, move |r: &mut Handle| SectionHandle(r.clone(), part));
    }
    engine
        .register_get("height", |s: &mut SectionHandle| s.with(|section, _| Ok(section.height.0)));
    engine.register_set("height", |s: &mut SectionHandle, height: Dynamic| -> Fallible<()> {
        let height = read(convert::json(&height)?, "height")?;
        s.with(|section, _| {
            section.height = height;
            Ok(())
        })
    });
    engine.register_fn("add", SectionHandle::add);
    rows::register(engine);
}

#[cfg(test)]
mod tests;
