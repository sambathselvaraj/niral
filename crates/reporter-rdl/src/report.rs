//! The report as a whole: data, parameters, page and components.

use crate::convert::{
    Converter, Dataset, Field, FieldSource, Kind, Labels, Names, Parameter, Place, map_results,
};
use crate::names::{color, font, format_string, language, points, quote, size};
use crate::vb::{self, Ast, Op};
use crate::xml::{Xml, find, is_true, list, name, text};
use crate::{DataSource, Imported, Note, sql};
use reporter_engine::model::{
    self, Align, Border, Borders, DefaultFrom, Fit, ImageItem, Item, ItemKind, LineItem, Options,
    PageSetup, Prop, Rectangle, Report, Section, Source, Style, Subreport, TextBox, TextPart, Top,
    VAlign,
};
use reporter_engine::units::Um;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Text put where Niral refuses to run, so that nothing wrong is shown in its place.
const BLOCK: &str = "not_converted";

pub(crate) struct Importer<'a> {
    pub names: Names,
    /// The files of shared datasets, by name.
    shared: Vec<(&'a str, Xml<'a>)>,
    missing: Vec<String>,
    reports: &'a HashMap<String, String>,
    images: HashMap<&'a str, Result<String, String>>,
    notes: Vec<Note>,
    guessed: Vec<String>,
    used_names: HashSet<String>,
    /// The number to try next for a name that is taken.
    next_number: HashMap<String, usize>,
    /// Where each remark is in `notes`.
    known_notes: HashMap<(String, Option<String>), usize>,
}

pub(crate) fn import<'a>(
    root: Xml<'a>,
    report_name: &str,
    shared: Vec<(&'a str, Xml<'a>)>,
    reports: &'a HashMap<String, String>,
) -> Imported {
    let mut i = Importer {
        names: Names::default(),
        shared,
        missing: Vec::new(),
        reports,
        images: HashMap::new(),
        notes: Vec::new(),
        guessed: Vec::new(),
        used_names: HashSet::new(),
        next_number: HashMap::new(),
        known_notes: HashMap::new(),
    };
    i.read_names(root);
    i.read_images(root);
    let (datasets, sources) = i.datasets(root);
    let parameters = i.parameters(root);

    let sections = list(root, "ReportSections", "ReportSection");
    if sections.len() > 1 {
        i.must_fix("", "Only the first of the report's sections was imported.", None);
    }
    let section = sections.first().copied().unwrap_or(root);
    // Up to 2008 the page belongs to the report itself.
    let page = find(section, "Page").unwrap_or(section);
    let body = find(section, "Body");
    let page_setup = i.page(page);
    let place = Place::default();
    let page_header = i.page_section(page, "PageHeader", &place);
    let page_footer = i.page_section(page, "PageFooter", &place);
    let body = Section {
        height: body.and_then(|b| length(b, "Height")).unwrap_or(Um::ZERO),
        items: body.map(|b| i.items(b, &place, 0)).unwrap_or_default(),
    };

    i.sweep(root);
    let used: Vec<_> =
        list(root, "DataSets", "DataSet").into_iter().filter_map(|d| i.shared_by(d)).collect();
    for shared in i.shared.clone() {
        if used.iter().any(|d| d.parent() == Some(shared.1)) {
            i.sweep(shared.1);
        }
    }

    let mut locale = model::LocaleSettings::default();
    match text(root, "Language").map(language) {
        Some(Some((tag, currency))) => {
            locale.language = tag.into();
            locale.currency = currency.into();
        }
        Some(None) => i.check(
            "",
            "Niral does not have the report's language. Choose one in the report's settings.",
            text(root, "Language"),
        ),
        None => {}
    }

    let mut script = String::new();
    if let Some(code) = text(root, "Code") {
        i.must_fix(
            "",
            "The report has code of its own in Visual Basic. It was kept in the report script as \
             a remark. Write the functions that are used again there.",
            None,
        );
        script = "// From SSRS, in Visual Basic:\n".into();
        code.trim().lines().for_each(|l| script += &format!("// {}\n", l.trim_end()));
    }
    if !i.guessed.is_empty() {
        let fields = i.guessed.join(", ");
        i.check(
            "",
            "The file does not say what kind of value these fields hold. Compare the results of \
             expressions that use them.",
            Some(&fields),
        );
    }

    let report = Report {
        schema_version: model::SCHEMA_VERSION,
        name: report_name.into(),
        page: page_setup,
        locale,
        parameters,
        datasets,
        script,
        design: None,
        page_header,
        body,
        page_footer,
        trusted: Vec::new(),
    };
    // What has to be done comes first.
    i.notes.sort_by_key(|n| !n.must_fix);
    Imported { report, data_sources: sources, missing: i.missing, notes: i.notes }
}

fn length(node: Xml, path: &str) -> Option<Um> {
    size(text(node, path)?)
}

/// `5` as a whole number if that is what the file says it is.
fn literal(text: &str, data_type: Option<&str>) -> Ast {
    let trimmed = text.trim();
    let typed = match data_type {
        Some("Integer") => trimmed.parse().ok().map(Ast::Int),
        Some("Float" | "Decimal") => trimmed.parse().ok().map(Ast::Num),
        Some("Boolean") => trimmed.to_ascii_lowercase().parse().ok().map(Ast::Bool),
        Some("DateTime") => {
            iso_date(trimmed).map(|d| Ast::Date(d.replace('-', "/"))).and_then(|d| {
                // Dates in expressions are written month first.
                let Ast::Date(d) = d else { return None };
                let [y, m, d] = d.split('/').collect::<Vec<_>>()[..] else { return None };
                Some(Ast::Date(format!("{m}/{d}/{y}")))
            })
        }
        _ => None,
    };
    typed.unwrap_or_else(|| Ast::Text(text.into()))
}

/// `2026-01-31`, `2026-01-31T14:30:00` or `1/31/2026 2:30:00 PM`, as a day and a time.
fn date_and_time(text: &str) -> Option<(String, String)> {
    let (day, time) = text.trim().split_once(['T', ' ']).unwrap_or((text.trim(), ""));
    let numbers = |text: &str, separator| -> Option<Vec<u32>> {
        text.split(separator).map(|p| p.parse().ok()).collect()
    };
    let (y, m, d) = match (numbers(day, '-').as_deref(), numbers(day, '/').as_deref()) {
        (Some([y, m, d]), _) if *y > 31 => (*y, *m, *d),
        // Design tools write their dates the American way.
        (_, Some([m, d, y])) if *y > 31 => (*y, *m, *d),
        _ => return None,
    };
    let time = time.trim().to_ascii_uppercase();
    let clock = time.trim_end_matches(['A', 'P', 'M']).trim_end();
    let clock = clock.split_once('.').map_or(clock, |(seconds, _)| seconds);
    let (hour, minute, second) = match numbers(clock, ':').as_deref() {
        _ if clock.is_empty() => (0, 0, 0),
        Some([h, m]) => (*h, *m, 0),
        Some([h, m, s]) => (*h, *m, *s),
        _ => return None,
    };
    let hour = match hour {
        12 if time.ends_with("AM") => 0,
        1..12 if time.ends_with("PM") => hour + 12,
        _ => hour,
    };
    let valid = (1..=12).contains(&m) && (1..=31).contains(&d);
    (valid && hour < 24 && minute < 60 && second < 60)
        .then(|| (format!("{y:04}-{m:02}-{d:02}"), format!("{hour:02}:{minute:02}:{second:02}")))
}

/// The day, unless there is a time with it.
fn iso_date(text: &str) -> Option<String> {
    date_and_time(text).filter(|(_, time)| time == "00:00:00").map(|(day, _)| day)
}

/// Whether the file gives a date parameter values with a time.
fn has_time(p: Xml) -> bool {
    let defaults = list(p, "DefaultValue/Values", "Value").into_iter();
    let choices = list(p, "ValidValues/ParameterValues", "ParameterValue");
    let choices = choices.into_iter().filter_map(|v| find(v, "Value"));
    defaults.chain(choices).filter_map(|v| v.text()).any(|v| {
        if !v.starts_with('=') {
            return date_and_time(v).is_some_and(|(_, time)| time != "00:00:00");
        }
        // Whatever starts from the clock, or moves by less than a day.
        let v = v.to_ascii_lowercase().replace(' ', "");
        [
            "now",
            "executiontime",
            "addhours",
            "addminutes",
            "timeserial",
            "\"h\"",
            "\"n\"",
            "interval.hour",
            "interval.minute",
        ]
        .iter()
        .any(|part| v.contains(part))
    })
}

/// An expression, or a fixed text.
pub(crate) fn value(source: &str, data_type: Option<&str>) -> Result<Ast, String> {
    match source.trim_start().strip_prefix('=') {
        Some(vb) => vb::parse(vb),
        None => Ok(literal(source, data_type)),
    }
}

/// What a subreport shows. `None` if an expression decides, or the file does not say.
pub(crate) fn inner_name<'a>(node: Xml<'a>) -> Option<&'a str> {
    text(node, "ReportName").map(last_part).filter(|n| !n.is_empty() && !n.starts_with('='))
}

/// The name at the end of a path on the report server, such as `/Datasets/Cities`.
fn last_part(path: &str) -> &str {
    let name = path.trim().rsplit(['/', '\\']).next().unwrap_or_default();
    let ending = name.len().checked_sub(4).and_then(|at| name.split_at_checked(at));
    match ending {
        Some((stem, end))
            if [".rsd", ".rds", ".rdl"].iter().any(|e| end.eq_ignore_ascii_case(e)) =>
        {
            stem
        }
        _ => name,
    }
}

/// The fields of a dataset.
fn fields(d: Xml) -> Vec<Field> {
    let field = |f: Xml| {
        // Written by the design tools, in a namespace of their own.
        let type_name = f.children().find(|n| n.tag_name().name() == "TypeName");
        let kind = type_name.and_then(|n| n.text()).map_or(Kind::Unknown, kind_of);
        let from = match (text(f, "DataField"), text(f, "Value")) {
            (Some(column), _) => FieldSource::Column(column.into()),
            (None, Some(v)) => match value(v, None) {
                Ok(ast) => FieldSource::Calculated(ast),
                Err(e) => FieldSource::Broken(e),
            },
            (None, None) => FieldSource::Broken("it has no value".into()),
        };
        Field { name: name(f).into(), from, kind }
    };
    list(d, "Fields", "Field").into_iter().map(field).collect()
}

pub(crate) fn blocked(source: &str) -> String {
    format!("{BLOCK}({})", quote(source.trim()))
}

impl<'a> Importer<'a> {
    // Notes.

    fn note(&mut self, must_fix: bool, item: &str, message: &str, original: Option<&str>) {
        let original = original.map(|o| o.trim().to_owned());
        // The same remark about many components is one note.
        let key = (message.to_owned(), original.clone());
        let at = *self.known_notes.entry(key).or_insert_with(|| {
            let message = message.into();
            self.notes.push(Note { must_fix, items: Vec::new(), message, original });
            self.notes.len() - 1
        });
        let items = &mut self.notes[at].items;
        if !item.is_empty() && items.last().is_none_or(|last| last != item) {
            items.push(item.into());
        }
    }

    pub fn must_fix(&mut self, item: &str, message: &str, original: Option<&str>) {
        self.note(true, item, message, original);
    }

    pub fn check(&mut self, item: &str, message: &str, original: Option<&str>) {
        self.note(false, item, message, original);
    }

    // Names.

    fn read_names(&mut self, root: Xml) {
        for d in list(root, "DataSets", "DataSet") {
            let mut fields = fields(d);
            // These name the fields of the shared dataset, and that one names the columns.
            let shared = self.shared_by(d).map(self::fields).unwrap_or_default();
            for field in &mut fields {
                let FieldSource::Column(column) = &field.from else { continue };
                let Some(there) = shared.iter().find(|s| s.name.eq_ignore_ascii_case(column))
                else {
                    continue;
                };
                field.from = match &there.from {
                    FieldSource::Column(column) => FieldSource::Column(column.clone()),
                    _ => FieldSource::Broken(format!(
                        "the shared dataset works out {column} with an expression of its own"
                    )),
                };
                if field.kind == Kind::Unknown {
                    field.kind = there.kind;
                }
            }
            self.names.datasets.push(Dataset { name: name(d).into(), fields });
        }
        for p in list(root, "ReportParameters", "ReportParameter") {
            let data_type = text(p, "DataType");
            let labels = if let Some(from) = find(p, "ValidValues/DataSetReference") {
                let dataset = text(from, "DataSetName").unwrap_or_default();
                let column = |path| {
                    let field = text(from, path)?;
                    self.column(dataset, field).ok()
                };
                match (column("ValueField"), column("LabelField")) {
                    (Some(value), Some(label)) => {
                        Labels::Dataset { dataset: dataset.into(), value, label }
                    }
                    _ => Labels::None,
                }
            } else {
                let items = list(p, "ValidValues/ParameterValues", "ParameterValue");
                let fixed = |v: Option<&str>| v.filter(|v| !v.starts_with('=')).map(str::to_owned);
                let items: Option<Vec<_>> = items
                    .into_iter()
                    .map(|v| {
                        let value = fixed(text(v, "Value"))?;
                        let label = fixed(text(v, "Label")).unwrap_or_else(|| value.clone());
                        Some((literal(&value, data_type), label))
                    })
                    .collect();
                items.filter(|i| !i.is_empty()).map_or(Labels::None, Labels::List)
            };
            self.names.parameters.push(Parameter {
                name: name(p).into(),
                kind: match data_type {
                    Some("Integer") => Kind::Int,
                    Some("Float") => Kind::Num,
                    Some("Boolean") => Kind::Bool,
                    Some("DateTime") => Kind::Date,
                    _ => Kind::Text,
                },
                multi: is_true(p, "MultiValue"),
                labels,
            });
        }
    }

    /// The column behind a field.
    fn column(&self, dataset: &str, field: &str) -> Result<String, String> {
        let d = self.names.datasets.iter().find(|d| d.name == dataset);
        let d = d.ok_or_else(|| format!("there is no dataset {dataset}"))?;
        let f = d.fields.iter().find(|f| f.name.eq_ignore_ascii_case(field));
        match f.map(|f| &f.from) {
            Some(FieldSource::Column(column)) => Ok(column.clone()),
            Some(_) => Err(format!("{field} is a calculated field")),
            None => Err(format!("dataset {dataset} has no field {field}")),
        }
    }

    fn read_images(&mut self, root: Xml<'a>) {
        for image in list(root, "EmbeddedImages", "EmbeddedImage") {
            let kind = text(image, "MIMEType").unwrap_or_default().trim().to_ascii_lowercase();
            let source = match kind.as_str() {
                "image/png" | "image/x-png" | "image/jpeg" | "image/jpg" => {
                    let data = text(image, "ImageData").unwrap_or_default();
                    let data: String = data.split_whitespace().collect();
                    let kind = if kind.ends_with("png") { "png" } else { "jpeg" };
                    Ok(format!("data:image/{kind};base64,{data}"))
                }
                _ => Err(format!("Niral shows only PNG and JPEG images, and this is {kind}")),
            };
            self.images.insert(name(image), source);
        }
    }

    // Data.

    /// The shared dataset that one of the report stands for, if its file was given.
    fn shared_by(&self, d: Xml) -> Option<Xml<'a>> {
        let wanted = last_part(text(d, "SharedDataSet/SharedDataSetReference")?);
        let (_, root) = self.shared.iter().find(|(name, _)| name.eq_ignore_ascii_case(wanted))?;
        find(*root, "DataSet")
    }

    fn datasets(&mut self, root: Xml) -> (Vec<model::Dataset>, Vec<DataSource>) {
        let mut sources: Vec<DataSource> = list(root, "DataSources", "DataSource")
            .into_iter()
            .map(|s| DataSource {
                name: name(s).into(),
                // Only the kind. The connection text can hold a password.
                provider: text(s, "ConnectionProperties/DataProvider").unwrap_or_default().into(),
                datasets: Vec::new(),
            })
            .collect();
        let mut out = Vec::new();
        for d in list(root, "DataSets", "DataSet") {
            let dataset = name(d).to_owned();
            let shared = self.shared_by(d);
            let source = if find(d, "SharedDataSet").is_some() && shared.is_none() {
                self.must_fix(
                    &dataset,
                    "This is a shared dataset, which is not part of the file. Import the report \
                     again together with the .rsd file of this name, or open the dataset and \
                     choose where its data comes from.",
                    text(d, "SharedDataSet/SharedDataSetReference"),
                );
                let reference = text(d, "SharedDataSet/SharedDataSetReference");
                let file = format!("{}.rsd", last_part(reference.unwrap_or(&dataset)));
                if !self.missing.contains(&file) {
                    self.missing.push(file);
                }
                None
            } else {
                let from = match shared {
                    None => text(d, "Query/DataSourceName").unwrap_or_default(),
                    Some(shared) => {
                        let wanted = text(shared, "Query/DataSourceReference").unwrap_or_default();
                        // The report may know the same data source by another name.
                        let same = |s: &Xml| {
                            text(*s, "DataSourceReference")
                                .is_some_and(|r| last_part(r) == last_part(wanted))
                        };
                        let known = list(root, "DataSources", "DataSource").into_iter().find(same);
                        known.map_or(last_part(wanted), name)
                    }
                };
                match sources.iter_mut().find(|s| s.name == from) {
                    Some(s) => s.datasets.push(dataset.clone()),
                    None => sources.push(DataSource {
                        name: from.into(),
                        provider: String::new(),
                        datasets: vec![dataset.clone()],
                    }),
                }
                Some(Source::Query {
                    connection: String::new(),
                    sql: self.query(d, shared, &dataset),
                })
            };
            let transform = self.dataset_filter(d, shared, &dataset);
            out.push(model::Dataset { name: dataset, source, column_types: Vec::new(), transform });
        }
        sources.retain(|s| !s.datasets.is_empty());
        (out, sources)
    }

    /// The query of a dataset, or of the shared one it stands for.
    fn query(&mut self, d: Xml, shared: Option<Xml>, dataset: &str) -> String {
        let given = if shared.is_some() {
            "SharedDataSet/QueryParameters"
        } else {
            "Query/QueryParameters"
        };
        let given = list(d, given, "QueryParameter");
        let d = shared.unwrap_or(d);
        let command = text(d, "Query/CommandText").unwrap_or_default();
        if command.trim_start().starts_with('=') {
            self.must_fix(
                dataset,
                "The query is put together by an expression. Write it as one query with \
                 parameters.",
                Some(command),
            );
            let lines: Vec<_> = command.trim().lines().map(|l| format!("-- {l}")).collect();
            return format!("-- From SSRS:\n{}\n", lines.join("\n"));
        }
        let is_procedure = text(d, "Query/CommandType") == Some("StoredProcedure");
        let mut names = Vec::new();
        for p in list(d, "Query/DataSetParameters", "DataSetParameter") {
            if given.iter().any(|g| name(*g).eq_ignore_ascii_case(name(p))) {
                continue;
            }
            self.must_fix(
                dataset,
                "The shared dataset has a parameter that the report does not fill in. Write its \
                 value into the query.",
                Some(&format!("{} {}", name(p), text(p, "DefaultValue").unwrap_or_default())),
            );
            let blocked = format!("{BLOCK}_{}", name(p).trim_start_matches(['@', ':']));
            names.push((name(p).to_owned(), blocked));
        }
        for p in given {
            let (from, source) = (name(p), text(p, "Value").unwrap_or_default());
            let plain = match value(source, None) {
                Ok(Ast::Member(item, value)) if value.eq_ignore_ascii_case("value") => {
                    match *item {
                        Ast::Item(kind, p) if kind.eq_ignore_ascii_case("parameters") => {
                            self.names.parameters.iter().find(|k| k.name.eq_ignore_ascii_case(&p))
                        }
                        _ => None,
                    }
                }
                _ => None,
            };
            let plain = plain.map(|p| (p.name.clone(), p.multi));
            let to = match plain {
                Some((to, multi)) => {
                    if multi && is_procedure {
                        self.must_fix(
                            dataset,
                            "SSRS gives a stored procedure several values as one text with \
                             commas. Niral gives it a list. Change the call or the procedure.",
                            Some(from),
                        );
                    }
                    to
                }
                None => {
                    self.must_fix(
                        dataset,
                        "A query parameter is not simply a parameter of the report. Work out its \
                         value inside the query.",
                        Some(&format!("{from} {source}")),
                    );
                    // A name that does not exist, so that the query cannot run by mistake.
                    format!("{BLOCK}_{}", from.trim_start_matches(['@', ':']))
                }
            };
            if !from.starts_with(['@', ':']) {
                self.must_fix(
                    dataset,
                    "The query marks its parameters by position. Write :name in each place.",
                    Some(from),
                );
            }
            names.push((from.to_owned(), to));
        }
        match text(d, "Query/CommandType") {
            Some("StoredProcedure") => {
                self.check(
                    dataset,
                    "The data comes from a stored procedure. Check that it runs with the \
                     connection you chose.",
                    None,
                );
                sql::procedure(command, &names)
            }
            Some("TableDirect") => format!("SELECT * FROM {}", command.trim()),
            _ => sql::rename(command.trim(), &names),
        }
    }

    /// Niral filters in a table or in the query, so a dataset's own filter becomes a script.
    fn dataset_filter(&mut self, d: Xml, shared: Option<Xml>, dataset: &str) -> Option<String> {
        let place = Place::default();
        // The filter of a shared dataset knows only its own fields and parameters.
        let first = shared.and_then(|shared| {
            let own = Dataset { name: dataset.into(), fields: fields(shared) };
            let own = Names { datasets: vec![own], parameters: Vec::new() };
            let names = std::mem::replace(&mut self.names, own);
            let (condition, _) = self.region_filter(shared, dataset, &place, dataset, false);
            self.names = names;
            condition
        });
        let (second, _) = self.region_filter(d, dataset, &place, dataset, false);
        let condition = match (first, second) {
            (Some(a), Some(b)) => format!("({a}) && ({b})"),
            (a, b) => a.or(b)?,
        };
        Some(format!(
            "// The filter from SSRS.\nlet kept = [];\nfor fields in rows {{\n    if {condition} \
             {{ kept.push(fields); }}\n}}\nkept"
        ))
    }

    /// The filters of a dataset, table or chart.
    pub fn region_filter(
        &mut self,
        node: Xml,
        item: &str,
        place: &Place,
        dataset: &str,
        can_rank: bool,
    ) -> (Option<String>, Option<Top>) {
        self.filters(node, item, place, Some(dataset), can_rank)
    }

    /// The filters of a group, where `place` is inside it.
    pub fn group_filter(
        &mut self,
        group: Xml,
        item: &str,
        place: &Place,
    ) -> (Option<String>, Option<Top>) {
        self.filters(group, item, place, None, true)
    }

    fn filters(
        &mut self,
        node: Xml,
        item: &str,
        place: &Place,
        dataset: Option<&str>,
        can_rank: bool,
    ) -> (Option<String>, Option<Top>) {
        for f in list(node, "Filters", "Filter") {
            let is = |operators: &[&str]| {
                text(f, "Operator").is_some_and(|o| operators.contains(&o.trim()))
            };
            let value = find(f, "FilterValues/FilterValue").and_then(|v| v.text());
            let value = value.unwrap_or_default().trim_start_matches('=').trim();
            let nothing = ["", "0", "\"\"", "false"].iter().any(|n| n.eq_ignore_ascii_case(value));
            if nothing && is(&["Equal", "GreaterThanOrEqual", "LessThanOrEqual"]) {
                self.check(
                    item,
                    "This filter also lets rows through that have no value. Compare the number of \
                     rows with SSRS.",
                    text(f, "FilterExpression"),
                );
            }
            if is(&["Like"]) {
                self.check(
                    item,
                    "This filter compares with a pattern. Niral tells capital letters from small \
                     ones, and only * stands for any text, not %. Compare the number of rows with \
                     SSRS.",
                    Some(value),
                );
            }
        }
        if find(node, "Filters").is_none() {
            return (None, None);
        }
        let mut converter = match dataset {
            Some(dataset) => Converter::for_dataset(&self.names, place, dataset),
            None => Converter::new(&self.names, place),
        };
        let result = filter(node, &mut converter, can_rank);
        let guessed = std::mem::take(&mut converter.guessed);
        self.remember(guessed);
        self.filter_result(item, result)
    }

    /// Fields whose missing type mattered. They become one note at the end.
    fn remember(&mut self, guessed: Vec<String>) {
        for g in guessed {
            if !self.guessed.contains(&g) {
                self.guessed.push(g);
            }
        }
    }

    /// A filter that could not be converted stops the report, because it would show too much.
    fn filter_result(
        &mut self,
        item: &str,
        result: Result<(Option<String>, Option<Top>), (String, String)>,
    ) -> (Option<String>, Option<Top>) {
        match result {
            Ok(filters) => filters,
            Err((reason, original)) => {
                self.must_fix(
                    item,
                    &format!(
                        "A filter was not converted: {reason}. The report does not run until \
                              you replace it."
                    ),
                    Some(&original),
                );
                (Some(blocked(&original)), None)
            }
        }
    }

    // Parameters.

    fn parameters(&mut self, root: Xml) -> Vec<model::Parameter> {
        let mut out = Vec::new();
        for (index, p) in list(root, "ReportParameters", "ReportParameter").into_iter().enumerate()
        {
            let item = name(p).to_owned();
            let (kind, multi) =
                (self.names.parameters[index].kind, self.names.parameters[index].multi);
            let data_type = match kind {
                Kind::Int => model::DataType::Integer,
                Kind::Num => model::DataType::Decimal,
                Kind::Bool => model::DataType::Boolean,
                Kind::Date => model::DataType::Date,
                _ => model::DataType::Text,
            };
            let has_time = data_type == model::DataType::Date && has_time(p);
            let data_type = if has_time { model::DataType::DateTime } else { data_type };
            if data_type == model::DataType::Date {
                self.check(
                    &item,
                    "SSRS lets people enter a time with this date. Niral asks for the day only. If \
                     the time matters, change its type to date and time.",
                    None,
                );
            }
            let prompt = text(p, "Prompt");
            let hidden = is_true(p, "Hidden") || prompt.is_none();
            let required = !is_true(p, "Nullable") && !is_true(p, "AllowBlank");
            let default_from = self.default_from(p, &item);
            let default = match default_from {
                Some(_) => None,
                None => self.default_value(p, &item, data_type, multi),
            };
            if hidden && required && default.is_none() && default_from.is_none() {
                self.must_fix(
                    &item,
                    "This parameter is hidden and has no value to start with. In SSRS it came from \
                     a link or a subscription. Give it a value, or show it.",
                    None,
                );
            }
            out.push(model::Parameter {
                label: prompt.unwrap_or(&item).trim().into(),
                data_type,
                multi,
                required,
                default,
                default_from,
                hidden,
                options: self.options(p, &item, data_type),
                name: item,
            });
        }
        out
    }

    /// The value to start with, where it comes from a dataset.
    fn default_from(&mut self, p: Xml, item: &str) -> Option<DefaultFrom> {
        let from = find(p, "DefaultValue/DataSetReference")?;
        let dataset = text(from, "DataSetName").unwrap_or_default();
        let value = self
            .known_before(p, dataset)
            .and_then(|()| self.column(dataset, text(from, "ValueField").unwrap_or_default()));
        match value {
            Ok(value) => Some(DefaultFrom { dataset: dataset.into(), value }),
            Err(reason) => {
                let message =
                    format!("The value filled in at the start was not converted: {reason}.");
                self.check(item, &message, Some(dataset));
                None
            }
        }
    }

    /// Whether the dataset uses only the parameters before this one, which are known by then.
    fn known_before(&self, p: Xml, dataset: &str) -> Result<(), String> {
        let root = p.document().root_element();
        let all = list(root, "DataSets", "DataSet");
        let Some(d) = all.into_iter().find(|d| name(*d) == dataset) else { return Ok(()) };
        let before: Vec<_> = list(root, "ReportParameters", "ReportParameter")
            .into_iter()
            .take_while(|other| *other != p)
            .map(name)
            .collect();
        for text in d.descendants().filter_map(|n| n.text()).filter(|t| t.starts_with('=')) {
            for used in parameters_in(text) {
                if !before.iter().any(|b| b.eq_ignore_ascii_case(used)) {
                    return Err(format!(
                        "the dataset {dataset} uses {used}, which is not asked before this one"
                    ));
                }
            }
        }
        Ok(())
    }

    fn default_value(
        &mut self,
        p: Xml,
        item: &str,
        data_type: model::DataType,
        multi: bool,
    ) -> Option<serde_json::Value> {
        if find(p, "DefaultValue/DataSetReference").is_some() {
            return None;
        }
        let values: Vec<_> = list(p, "DefaultValue/Values", "Value")
            .into_iter()
            .filter_map(|v| v.text())
            .filter(|v| !v.trim().is_empty())
            .collect();
        let mut fixed = Vec::new();
        let mut codes = Vec::new();
        for v in &values {
            if !v.starts_with('=') {
                let Some(json) = json_value(v, data_type) else {
                    self.check(
                        item,
                        "The value filled in at the start could not be read, and was left out.",
                        Some(v),
                    );
                    return None;
                };
                codes.push(match &json {
                    serde_json::Value::String(s) => quote(s),
                    other => other.to_string(),
                });
                fixed.push(json);
                continue;
            }
            match value(v, None).and_then(|ast| self.convert(&ast, &Place::default())) {
                Ok(code) => codes.push(code.text),
                Err(reason) => {
                    let message =
                        format!("The value filled in at the start was not converted: {reason}.");
                    self.check(item, &message, Some(v));
                    return None;
                }
            }
        }
        Some(match (fixed.len() == values.len(), multi, codes.len()) {
            (_, _, 0) => return None,
            (true, true, _) => fixed.into(),
            (true, false, _) => fixed.swap_remove(0),
            // One expression can already give a list.
            (false, _, 1) => format!("={}", codes[0]).into(),
            (false, _, _) => format!("=[{}]", codes.join(", ")).into(),
        })
    }

    fn options(&mut self, p: Xml, item: &str, data_type: model::DataType) -> Option<Options> {
        let valid = find(p, "ValidValues")?;
        if let Some(from) = find(valid, "DataSetReference") {
            let dataset = text(from, "DataSetName").unwrap_or_default();
            let value = self
                .known_before(p, dataset)
                .and_then(|()| self.column(dataset, text(from, "ValueField").unwrap_or_default()));
            let label = match text(from, "LabelField") {
                Some(label) => self.column(dataset, label),
                None => value.clone(),
            };
            return match (value, label) {
                (Ok(value), Ok(label)) => {
                    Some(Options::Dataset { dataset: dataset.into(), value, label })
                }
                (Err(reason), _) | (_, Err(reason)) => {
                    let message = format!(
                        "The choices were not converted: {reason}. Any value can be typed in now."
                    );
                    self.must_fix(item, &message, None);
                    None
                }
            };
        }
        let mut items = Vec::new();
        for v in list(valid, "ParameterValues", "ParameterValue") {
            let value = text(v, "Value").unwrap_or_default();
            let label = text(v, "Label").unwrap_or(value);
            if value.starts_with('=') || label.starts_with('=') {
                self.must_fix(
                    item,
                    "The choices are worked out by expressions. Any value can be typed in now.",
                    Some(if value.starts_with('=') { value } else { label }),
                );
                return None;
            }
            let Some(json) = json_value(value, data_type) else {
                self.must_fix(
                    item,
                    "One of the choices could not be read, and was left out.",
                    Some(value),
                );
                continue;
            };
            items.push(model::OptionItem { value: json, label: label.into() });
        }
        (!items.is_empty()).then_some(Options::List { items })
    }

    // Page.

    fn page(&mut self, page: Xml) -> PageSetup {
        let at = |path, usual| length(page, path).unwrap_or(usual);
        if text(page, "Columns").is_some_and(|c| c.trim() != "1") {
            self.check("", "The page had several columns. Niral prints one.", None);
        }
        PageSetup {
            width: at("PageWidth", Um(215_900)),
            height: at("PageHeight", Um(279_400)),
            margin_top: at("TopMargin", Um::ZERO),
            margin_right: at("RightMargin", Um::ZERO),
            margin_bottom: at("BottomMargin", Um::ZERO),
            margin_left: at("LeftMargin", Um::ZERO),
        }
    }

    fn page_section(&mut self, page: Xml<'a>, path: &str, place: &Place) -> Section {
        let Some(section) = find(page, path) else { return Section::default() };
        let what = if path == "PageHeader" { "Page header" } else { "Page footer" };
        // Off unless the file turns it on.
        if !is_true(section, "PrintOnFirstPage") || !is_true(section, "PrintOnLastPage") {
            self.check(
                what,
                "SSRS leaves it out on the first or last page. Niral prints it on all.",
                None,
            );
        }
        Section {
            height: length(section, "Height").unwrap_or(Um::ZERO),
            items: self.items(section, place, 0),
        }
    }

    // Components.

    pub fn items(&mut self, parent: Xml<'a>, place: &Place, depth: usize) -> Vec<Item> {
        let Some(items) = find(parent, "ReportItems") else { return Vec::new() };
        let mut items: Vec<_> = items.children().filter(|n| n.is_element()).collect();
        // What comes later covers what came before.
        items.sort_by_key(|n| -> i64 {
            text(*n, "ZIndex").and_then(|z| z.trim().parse().ok()).unwrap_or(0)
        });
        items.into_iter().filter_map(|node| self.item(node, place, depth)).collect()
    }

    /// A name no other component has. SSRS makes sure of that, but not for what is added here.
    pub fn unique(&mut self, wanted: &str) -> String {
        let wanted = if wanted.is_empty() { "Item" } else { wanted };
        let mut name = wanted.to_owned();
        while !self.used_names.insert(name.clone()) {
            let n = self.next_number.entry(wanted.to_owned()).or_insert(1);
            *n += 1;
            name = format!("{wanted}_{n}");
        }
        name
    }

    fn item(&mut self, node: Xml<'a>, place: &Place, depth: usize) -> Option<Item> {
        let at = |path| length(node, path).unwrap_or(Um::ZERO);
        let (mut x, mut y) = (at("Left"), at("Top"));
        let (mut width, mut height) = (at("Width"), at("Height"));
        // A line can run up or to the left.
        if width < Um::ZERO {
            x += width;
            width = -width;
        }
        if height < Um::ZERO {
            y += height;
            height = -height;
        }
        let item = self.unique(name(node));
        let kind = self.kind(node, &item, place, depth)?;
        if find(node, "PageBreak/BreakLocation").is_some() {
            self.check(&item, "A page break before or after this component was left out.", None);
        }
        Some(Item {
            visible: self.visible(node, &item, place),
            x: x.max(Um::ZERO),
            y: y.max(Um::ZERO),
            width,
            height,
            new_page: false,
            kind,
            name: item,
        })
    }

    /// `None` for what is not a component.
    pub fn kind(
        &mut self,
        node: Xml<'a>,
        item: &str,
        place: &Place,
        depth: usize,
    ) -> Option<ItemKind> {
        let what = node.tag_name().name();
        if depth > 20 {
            return Some(self.placeholder(item, "Components nested too deeply"));
        }
        Some(match what {
            "Textbox" => ItemKind::Text(self.textbox(node, item, place)),
            "Rectangle" => {
                let style = find(node, "Style");
                ItemKind::Rectangle(Rectangle {
                    background: style.and_then(|s| self.background(s, item, place)),
                    border: style.map(|s| self.borders(s, item, place)).unwrap_or_default(),
                    items: self.items(node, place, depth + 1),
                })
            }
            "Line" => {
                let border = find(node, "Style").map(|s| self.borders(s, item, place));
                let border = border.and_then(|b| b.top);
                ItemKind::Line(LineItem {
                    thickness: border.as_ref().map_or(Um(353), |b| b.width),
                    color: border.map_or_else(|| "#000000".into(), |b| b.color),
                })
            }
            "Image" => self.image(node, item),
            "Tablix" => self.tablix(node, item, place),
            "Chart" => self.chart(node, item),
            "Subreport" => self.subreport(node, item, place),
            "GaugePanel" => self.placeholder(item, "A gauge"),
            "Map" => self.placeholder(item, "A map"),
            "CustomReportItem" => self.placeholder(item, "A custom component"),
            _ => return None,
        })
    }

    /// Something in the place of a component that Niral does not have.
    pub fn placeholder(&mut self, item: &str, what: &str) -> ItemKind {
        self.must_fix(item, &format!("{what} was not imported. A box marks its place."), None);
        ItemKind::Text(TextBox {
            text: format!("{what} from SSRS ({item}) was not imported"),
            format: None,
            parts: Vec::new(),
            style: Style {
                color: "#b3261e".into(),
                background: Some("#fdecea".into()),
                border: Borders::all(Border { width: Um(200), color: "#b3261e".into() }),
                ..Style::default()
            },
        })
    }

    pub fn convert(&mut self, ast: &Ast, place: &Place) -> Result<crate::convert::Code, String> {
        let mut converter = Converter::new(&self.names, place);
        let result = converter.convert(ast);
        let guessed = std::mem::take(&mut converter.guessed);
        self.remember(guessed);
        result
    }

    /// The condition for showing something, from the one for hiding it.
    pub fn visible(&mut self, node: Xml, item: &str, place: &Place) -> Prop<bool> {
        if find(node, "Visibility/ToggleItem").is_some() {
            self.check(
                item,
                "SSRS shows or hides this with a click. Paper cannot, so it stays as it is when \
                 the report opens.",
                None,
            );
        }
        let Some(hidden) = text(node, "Visibility/Hidden") else { return true.into() };
        if !hidden.trim_start().starts_with('=') {
            return (!hidden.trim().eq_ignore_ascii_case("true")).into();
        }
        let shown = value(hidden, None).and_then(|ast| {
            let mut converter = Converter::new(&self.names, place);
            converter.truth(&Ast::Not(ast.into()))
        });
        Prop::Expr(match shown {
            Ok(code) => format!("={}", code.text),
            Err(reason) => {
                self.must_fix(
                    item,
                    &format!(
                        "The rule for hiding it was not converted: {reason}. The report does \
                              not run until you replace it."
                    ),
                    Some(hidden),
                );
                format!("={}", blocked(hidden))
            }
        })
    }

    fn subreport(&mut self, node: Xml<'a>, item: &str, place: &Place) -> ItemKind {
        let Some(name) = inner_name(node) else {
            return self.placeholder(item, "A subreport chosen by an expression");
        };
        let report = self.reports.get(&name.to_lowercase()).cloned().unwrap_or_default();
        if report.is_empty() {
            let message = format!(
                "It shows the report \"{name}\". Import and publish that one too, and then choose it \
                 here."
            );
            self.must_fix(item, &message, None);
        } else {
            let message = format!(
                "It shows the report \"{name}\", which is found by its name. Check that it is the \
                 right one and that it is published."
            );
            self.check(item, &message, None);
        }
        let mut parameters = BTreeMap::new();
        for p in list(node, "Parameters", "Parameter") {
            let (key, source) = (self::name(p), text(p, "Value").unwrap_or_default());
            if text(p, "Omit").is_some_and(|o| !o.trim().eq_ignore_ascii_case("false")) {
                self.must_fix(
                    item,
                    &format!(
                        "SSRS can leave out the parameter \"{key}\". It was left out for good. Give \
                         it a value if the other report needs one."
                    ),
                    text(p, "Omit"),
                );
                continue;
            }
            // Without a value it is null there, and not the default of the other report.
            let given = match source.trim_start().starts_with('=') || source.is_empty() {
                false => source.to_owned(),
                true if source.is_empty() => "=()".into(),
                true => match value(source, None).and_then(|ast| self.convert(&ast, place)) {
                    Ok(code) => format!("={}", code.text),
                    Err(reason) => {
                        let message = format!(
                            "The value for \"{key}\" was not converted: {reason}. The report does \
                             not run until you replace it."
                        );
                        self.must_fix(item, &message, Some(source));
                        format!("={}", blocked(source))
                    }
                },
            };
            parameters.insert(key.to_owned(), given);
        }
        if let Some(said) = text(node, "NoRowsMessage") {
            self.check(
                item,
                "The text for when the other report has no data was left out. Write it into the \
                 tables of that report.",
                Some(said),
            );
        }
        let borders = find(node, "Style").map(|s| self.borders(s, item, place));
        if borders.is_some_and(|b| b != Borders::default()) {
            self.check(item, "The line around the other report was left out.", None);
        }
        ItemKind::Subreport(Subreport { report, parameters })
    }

    fn image(&mut self, node: Xml<'a>, item: &str) -> ItemKind {
        let source = text(node, "Value").unwrap_or_default().trim();
        let fit = match text(node, "Sizing") {
            Some("Fit") => Fit::Stretch,
            _ => Fit::Contain,
        };
        let embedded = text(node, "Source") == Some("Embedded");
        if !embedded || source.starts_with('=') {
            // An outside address is never opened from here.
            let what = match text(node, "Source") {
                Some("External") => "An image from another address",
                Some("Database") => "An image from the database",
                _ => "An image chosen by an expression",
            };
            return self.placeholder(item, what);
        }
        match self.images.get(source).cloned() {
            Some(Ok(source)) => ItemKind::Image(ImageItem { source, fit }),
            Some(Err(reason)) => {
                self.must_fix(item, &format!("{reason}."), None);
                self.placeholder(item, "An image")
            }
            None => self.placeholder(item, "An image that is missing from the file"),
        }
    }

    // Text and looks.

    fn textbox(&mut self, node: Xml, item: &str, place: &Place) -> TextBox {
        let paragraphs = list(node, "Paragraphs", "Paragraph");
        let mut runs: Vec<(Xml, Xml, bool)> = Vec::new();
        for (i, p) in paragraphs.iter().enumerate() {
            for (n, run) in list(*p, "TextRuns", "TextRun").into_iter().enumerate() {
                runs.push((*p, run, i > 0 && n == 0));
            }
        }
        // The look comes from the first run that says something.
        let main = runs.iter().find(|r| text(r.1, "Value").is_some()).or(runs.first()).copied();
        let style = self.style(node, main.map(|(p, run, _)| (p, run)), item, place);
        let said: Vec<_> = runs.iter().filter(|r| text(r.1, "Value").is_some()).collect();
        let align = |p: Xml| text(p, "Style/TextAlign").unwrap_or_default().to_owned();
        if said.iter().any(|r| align(r.0) != align(said[0].0)) {
            self.check(
                item,
                "Its paragraphs were aligned differently. Niral aligns a text in one way.",
                None,
            );
        }
        if runs.iter().any(|r| text(r.1, "MarkupType") == Some("HTML")) {
            self.check(item, "The text can contain HTML, which Niral prints as it is.", None);
        }
        if find(node, "HideDuplicates").is_some() {
            self.check(item, "SSRS leaves out repeated values here. Niral prints them all.", None);
        }

        let looks: Vec<_> = runs.iter().map(|r| self.look(r.1, item, place)).collect();
        let first = look_of(&style);
        if runs.iter().zip(&looks).any(|(r, l)| text(r.1, "Value").is_some() && *l != first) {
            let parts = self.parts(&runs, looks, &first, item, place);
            return TextBox { text: String::new(), format: None, parts, style };
        }
        let (text_value, format) = match &runs[..] {
            [] => (String::new(), None),
            [(_, run, _)] => self.single_run(*run, item, place),
            _ => (self.many_runs(&runs, item, place), None),
        };
        TextBox { text: text_value, format, parts: Vec::new(), style }
    }

    /// Runs that do not all look the same. `first` is the look of the text as a whole.
    fn parts(
        &mut self,
        runs: &[(Xml, Xml, bool)],
        looks: Vec<TextPart>,
        first: &TextPart,
        item: &str,
        place: &Place,
    ) -> Vec<TextPart> {
        let mut parts: Vec<TextPart> = Vec::new();
        for ((_, run, new_line), look) in runs.iter().zip(looks) {
            if *new_line {
                match parts.last_mut() {
                    Some(last) if !last.text.starts_with('=') => last.text.push('\n'),
                    _ => parts.push(TextPart { text: "\n".into(), ..TextPart::default() }),
                }
            }
            let (text, format) = self.single_run(*run, item, place);
            if text.is_empty() {
                continue;
            }
            parts.push(TextPart {
                text,
                format,
                font: look.font.filter(|f| Some(f) != first.font.as_ref()),
                size: look.size.filter(|s| Some(s) != first.size.as_ref()),
                bold: look.bold.filter(|b| Some(b) != first.bold.as_ref()),
                italic: look.italic.filter(|i| Some(i) != first.italic.as_ref()),
                color: look.color.filter(|c| Some(c) != first.color.as_ref()),
            });
        }
        parts
    }

    fn single_run(&mut self, run: Xml, item: &str, place: &Place) -> (String, Option<String>) {
        let source = find(run, "Value").and_then(|v| v.text()).unwrap_or_default();
        if !source.starts_with('=') {
            return (source.to_owned(), None);
        }
        let result = value(source, None).and_then(|ast| {
            let code = self.convert(&ast, place)?;
            // SSRS writes True, with a capital.
            if code.kind == Kind::Bool {
                return Converter::new(&self.names, place).join(&[&ast]);
            }
            Ok(code)
        });
        match result {
            Ok(code) => {
                let format = text(run, "Style/Format")
                    .filter(|_| !matches!(code.kind, Kind::Text | Kind::Bool | Kind::Empty))
                    .and_then(|f| self.format(f, code.kind, item));
                (format!("={}", code.text), format)
            }
            Err(reason) => (self.unconverted_text(source, &reason, item), None),
        }
    }

    fn many_runs(&mut self, runs: &[(Xml, Xml, bool)], item: &str, place: &Place) -> String {
        let mut parts = Vec::new();
        let mut original = String::new();
        let mut problem = None;
        for (_, run, new_line) in runs {
            if *new_line {
                parts.push(Ast::Text("\n".into()));
                original.push('\n');
            }
            let source = find(*run, "Value").and_then(|v| v.text()).unwrap_or_default();
            original.push_str(source);
            match value(source, None) {
                Ok(ast) if source.starts_with('=') => {
                    let kind = self.convert(&ast, place).map(|c| c.kind).unwrap_or(Kind::Unknown);
                    let format = text(*run, "Style/Format")
                        .filter(|_| !matches!(kind, Kind::Text | Kind::Bool | Kind::Empty));
                    parts.push(match format {
                        Some(format) => Ast::Call(
                            Ast::Name("Format".into()).into(),
                            vec![ast, Ast::Text(format.into())],
                        ),
                        None => ast,
                    });
                }
                Ok(ast) => parts.push(ast),
                Err(reason) => problem = Some(reason),
            }
        }
        if parts.iter().all(|p| matches!(p, Ast::Text(_))) && problem.is_none() {
            return original;
        }
        // Neighbouring fixed texts read better as one.
        let mut merged: Vec<Ast> = Vec::new();
        for part in parts {
            match (merged.last_mut(), part) {
                (_, Ast::Text(t)) if t.is_empty() => {}
                (Some(Ast::Text(before)), Ast::Text(t)) => before.push_str(&t),
                (_, part) => merged.push(part),
            }
        }
        let result = match problem {
            Some(reason) => Err(reason),
            None => {
                let mut converter = Converter::new(&self.names, place);
                converter.join(&merged.iter().collect::<Vec<_>>())
            }
        };
        match result {
            Ok(code) => format!("={}", code.text),
            Err(reason) => self.unconverted_text(&original, &reason, item),
        }
    }

    /// Shows the original, so that nobody takes the box for empty.
    fn unconverted_text(&mut self, source: &str, reason: &str, item: &str) -> String {
        let message =
            format!("Its expression was not converted: {reason}. The box shows the original.");
        self.must_fix(item, &message, Some(source));
        format!("⚠ {}", source.trim())
    }

    pub fn format(&mut self, format: &str, kind: Kind, item: &str) -> Option<String> {
        if format.trim_start().starts_with('=') {
            self.check(
                item,
                "Its format is worked out by an expression, which was left out.",
                Some(format),
            );
            return None;
        }
        match format_string(format, kind) {
            Ok(f) => (!f.is_empty()).then_some(f),
            Err(_) => {
                // Usually brackets around negative numbers.
                let first = format.split(';').next().and_then(|f| format_string(f, kind).ok());
                let message = if first.is_some() {
                    "Niral has one format for all numbers, so negative ones get a minus sign."
                } else {
                    "Niral does not have this format. The value is shown without it."
                };
                self.check(item, message, Some(format));
                first.filter(|f| !f.is_empty())
            }
        }
    }

    fn style(&mut self, node: Xml, main: Option<(Xml, Xml)>, item: &str, place: &Place) -> Style {
        // SSRS starts from Arial in 10 points, without any space around the text.
        let mut style = Style { padding: Um::ZERO, ..Style::default() };
        let look = match main {
            Some((_, run)) => self.look(run, item, place),
            None => TextPart { size: Some(10.0.into()), ..TextPart::default() },
        };
        style.font = look.font.unwrap_or_default();
        style.size = look.size.unwrap_or(style.size);
        style.bold = look.bold.unwrap_or(style.bold);
        style.italic = look.italic.unwrap_or(style.italic);
        style.color = look.color.unwrap_or(style.color);
        if let Some(align) = main.and_then(|(paragraph, _)| text(paragraph, "Style/TextAlign")) {
            style.align = match align.trim() {
                "Left" => Align::Left,
                "Center" => Align::Center,
                "Right" => Align::Right,
                "General" | "Default" => Align::Auto,
                _ => {
                    self.check(
                        item,
                        "The alignment is worked out by an expression, which was left out.",
                        Some(align),
                    );
                    Align::Auto
                }
            };
        }
        let Some(s) = find(node, "Style") else { return style };
        style.background = self.background(s, item, place);
        style.border = self.borders(s, item, place);
        style.valign = match text(s, "VerticalAlign").map(str::trim) {
            Some("Middle") => VAlign::Middle,
            Some("Bottom") => VAlign::Bottom,
            _ => VAlign::Top,
        };
        let sides = ["PaddingLeft", "PaddingRight", "PaddingTop", "PaddingBottom"]
            .map(|p| length(s, p).unwrap_or(Um::ZERO));
        style.padding = sides[0].max(Um::ZERO);
        if sides.iter().any(|p| (p.0 - sides[0].0).abs() > 400) {
            self.check(
                item,
                "The space around the text differed by side. Niral uses that of the left side.",
                None,
            );
        }
        if text(s, "WritingMode").is_some_and(|w| !matches!(w, "Horizontal" | "Default")) {
            self.check(item, "Niral does not turn text sideways.", None);
        }
        style
    }

    /// How a run looks, with nothing left open.
    fn look(&mut self, run: Xml, item: &str, place: &Place) -> TextPart {
        let mut style = Style { size: 10.0.into(), ..Style::default() };
        if let Some(s) = find(run, "Style") {
            if let Some(family) = text(s, "FontFamily") {
                let (family, unknown) = font(family);
                if unknown || text(s, "FontFamily").is_some_and(|f| f.starts_with('=')) {
                    self.check(
                        item,
                        "Niral uses its own font in place of this one.",
                        text(s, "FontFamily"),
                    );
                }
                style.font = family;
            }
            if let Some(source) = text(s, "FontSize") {
                let size = |t: &str| points(t).map(|p| p.clamp(1.0, 500.0));
                let number = |p: f32| p.to_string().parse().ok().map(Ast::Num);
                match self.property(source, item, place, &|t| number(size(t)?)) {
                    Some(Prop::Literal(t)) => match size(&t) {
                        Some(p) => style.size = p.into(),
                        None => self.check(item, "The font size could not be read.", Some(source)),
                    },
                    Some(Prop::Expr(code)) => style.size = Prop::Expr(code),
                    None => {}
                }
            }
            style.bold = self.flag(s, "FontWeight", item, place, |t| {
                matches!(
                    t.to_ascii_lowercase().as_str(),
                    "bold" | "semibold" | "extrabold" | "heavy" | "600" | "700" | "800" | "900"
                )
            });
            style.italic =
                self.flag(s, "FontStyle", item, place, |t| t.eq_ignore_ascii_case("italic"));
            if let Some(color) = self.color(s, "Color", item, place).flatten() {
                style.color = color;
            }
            if text(s, "TextDecoration").is_some_and(|t| !matches!(t, "None" | "Default")) {
                self.check(item, "Niral does not underline or strike out text.", None);
            }
        }
        look_of(&style)
    }

    /// A property that is a fixed text or an expression. `map` turns the texts that the
    /// expression can result in into what Niral expects.
    fn property(
        &mut self,
        source: &str,
        item: &str,
        place: &Place,
        map: &dyn Fn(&str) -> Option<Ast>,
    ) -> Option<Prop<String>> {
        if !source.trim_start().starts_with('=') {
            return Some(Prop::Literal(source.trim().into()));
        }
        let result = value(source, None)
            .and_then(|ast| map_results(&ast, map))
            .and_then(|ast| self.convert(&ast, place));
        match result {
            Ok(code) => Some(Prop::Expr(format!("={}", code.text))),
            Err(reason) => {
                let message = format!("A rule for its look was left out: {reason}.");
                self.check(item, &message, Some(source));
                None
            }
        }
    }

    fn flag(
        &mut self,
        style: Xml,
        path: &str,
        item: &str,
        place: &Place,
        is_on: impl Fn(&str) -> bool,
    ) -> Prop<bool> {
        let Some(source) = text(style, path) else { return false.into() };
        match self.property(source, item, place, &|t| Some(Ast::Bool(is_on(t)))) {
            Some(Prop::Literal(t)) => is_on(&t).into(),
            Some(Prop::Expr(code)) => Prop::Expr(code),
            None => false.into(),
        }
    }

    /// `Some(None)` for a colour that is transparent.
    fn color(
        &mut self,
        style: Xml,
        path: &str,
        item: &str,
        place: &Place,
    ) -> Option<Option<String>> {
        let source = text(style, path)?;
        let map = |t: &str| color(t).map(|c| c.map_or(Ast::Nothing, Ast::Text));
        match self.property(source, item, place, &map)? {
            Prop::Literal(t) => {
                let found = color(&t);
                if found.is_none() {
                    self.check(item, "Niral does not know this colour.", Some(source));
                }
                found
            }
            Prop::Expr(code) => Some(Some(code)),
        }
    }

    fn background(&mut self, style: Xml, item: &str, place: &Place) -> Option<String> {
        if find(style, "BackgroundImage").is_some() {
            self.check(item, "An image in the background was left out.", None);
        }
        self.color(style, "BackgroundColor", item, place).flatten()
    }

    /// Each side takes what it does not say itself from the general border.
    pub fn borders(&mut self, style: Xml, item: &str, place: &Place) -> Borders {
        let mut side = |own: &str| {
            let pick = |part: &str| {
                let own = format!("{own}/{part}");
                match text(style, &own) {
                    Some(_) => own,
                    None => format!("Border/{part}"),
                }
            };
            let kind = text(style, &pick("Style"))?.trim();
            match kind {
                "None" | "Default" => return None,
                "Solid" => {}
                _ => self.check(item, "Niral draws every border as a plain line.", Some(kind)),
            }
            let color =
                self.color(style, &pick("Color"), item, place).unwrap_or(Some("#000000".into()))?;
            let width = length(style, &pick("Width")).unwrap_or(Um(353));
            Some(Border { width: width.max(Um(1)), color })
        };
        Borders {
            top: side("TopBorder"),
            right: side("RightBorder"),
            bottom: side("BottomBorder"),
            left: side("LeftBorder"),
        }
    }
}

/// The look of a text as a whole, to compare that of its parts with.
fn look_of(style: &Style) -> TextPart {
    TextPart {
        font: Some(style.font.clone()),
        size: Some(style.size.clone()),
        bold: Some(style.bold.clone()),
        italic: Some(style.italic.clone()),
        color: Some(style.color.clone()),
        ..TextPart::default()
    }
}

/// The names after `Parameters!` in an expression.
fn parameters_in(source: &str) -> impl Iterator<Item = &str> {
    const START: &str = "parameters!";
    let lower = source.to_ascii_lowercase();
    let ends: Vec<_> = lower.match_indices(START).map(|(at, _)| at + START.len()).collect();
    ends.into_iter().map(|at| {
        let rest = &source[at..];
        let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
        &rest[..end]
    })
}

fn kind_of(type_name: &str) -> Kind {
    match type_name.trim().trim_start_matches("System.") {
        "Int16" | "Int32" | "Int64" | "Byte" | "SByte" | "UInt16" | "UInt32" => Kind::Int,
        "Decimal" | "Double" | "Single" | "UInt64" => Kind::Num,
        "String" | "Guid" | "Char" => Kind::Text,
        "DateTime" | "DateTimeOffset" => Kind::Date,
        "Boolean" => Kind::Bool,
        _ => Kind::Unknown,
    }
}

/// A value of a parameter as the report stores it, unless it is not of the parameter's type.
fn json_value(text: &str, data_type: model::DataType) -> Option<serde_json::Value> {
    let trimmed = text.trim();
    match data_type {
        model::DataType::Integer => trimmed.parse::<i64>().ok().map(Into::into),
        model::DataType::Decimal => {
            trimmed.parse::<rust_decimal::Decimal>().ok().map(|_| trimmed.into())
        }
        model::DataType::Boolean => {
            trimmed.to_ascii_lowercase().parse::<bool>().ok().map(Into::into)
        }
        model::DataType::Date => date_and_time(trimmed).map(|(day, _)| day.into()),
        model::DataType::DateTime => {
            date_and_time(trimmed).map(|(day, time)| format!("{day}T{time}").into())
        }
        model::DataType::Text => Some(text.into()),
    }
}

/// All filters as one condition, and how many of the largest to keep after it. An error comes with
/// the original.
fn filter(
    node: Xml,
    converter: &mut Converter,
    can_rank: bool,
) -> Result<(Option<String>, Option<Top>), (String, String)> {
    let mut all: Vec<String> = Vec::new();
    let mut top: Option<Top> = None;
    for f in list(node, "Filters", "Filter") {
        let left = text(f, "FilterExpression").unwrap_or_default();
        let operator = text(f, "Operator").unwrap_or_default().trim();
        let values = list(f, "FilterValues", "FilterValue");
        let shown: Vec<_> = values.iter().filter_map(|v| v.text()).collect();
        let original = format!("{left} {operator} {}", shown.join(", "));
        let mut one = || -> Result<Option<String>, String> {
            // SSRS goes through them in order, and Niral always does this one last.
            if top.is_some() {
                return Err("another filter comes after Top N or Bottom N".into());
            }
            let subject = value(left, None)?;
            let mut parsed = Vec::new();
            for v in &values {
                parsed.push(value(v.text().unwrap_or_default(), v.attribute("DataType"))?);
            }
            let mut compare = |op, to: &Ast| {
                converter.truth(&Ast::Binary(op, subject.clone().into(), to.clone().into()))
            };
            let op = match operator {
                "Equal" => Op::Equal,
                "NotEqual" => Op::NotEqual,
                "GreaterThan" => Op::Greater,
                "GreaterThanOrEqual" => Op::GreaterEqual,
                "LessThan" => Op::Less,
                "LessThanOrEqual" => Op::LessEqual,
                "Between" => {
                    let [from, to] = &parsed[..] else { return Err("it needs two values".into()) };
                    let from = compare(Op::GreaterEqual, from)?;
                    let to = compare(Op::LessEqual, to)?;
                    return Ok(Some(format!("({}) && ({})", from.text, to.text)));
                }
                "In" => {
                    let mut any = Vec::new();
                    for v in &parsed {
                        // A parameter with several values.
                        let list = converter.convert(v)?;
                        any.push(if list.kind == Kind::List {
                            let subject = converter.convert(&subject)?;
                            format!("{}.contains({})", list.text, subject.text)
                        } else {
                            let equal =
                                Ast::Binary(Op::Equal, subject.clone().into(), v.clone().into());
                            converter.truth(&equal)?.text
                        });
                    }
                    if any.is_empty() {
                        return Err("it has no values".into());
                    }
                    let any: Vec<_> = any.iter().map(|a| format!("({a})")).collect();
                    return Ok(Some(any.join(" || ")));
                }
                "Like" => {
                    let [pattern] = &parsed[..] else { return Err("it needs one value".into()) };
                    return Ok(Some(converter.like(&subject, pattern)?.text));
                }
                "TopN" | "BottomN" | "TopPercent" | "BottomPercent" if can_rank => {
                    let [count] = &parsed[..] else { return Err("it needs one value".into()) };
                    let count = converter.number(count)?.text;
                    top = Some(Top {
                        by: converter.convert(&subject)?.text,
                        count: match count.parse() {
                            Ok(count) => model::Prop::Literal(count),
                            Err(_) => model::Prop::Expr(format!("={count}")),
                        },
                        percent: operator.ends_with("Percent"),
                        smallest: operator.starts_with("Bottom"),
                    });
                    return Ok(None);
                }
                "TopN" | "BottomN" | "TopPercent" | "BottomPercent" => {
                    return Err("Niral has Top N and Bottom N only for tables and groups".into());
                }
                _ => return Err(format!("Niral has no filter {operator}")),
            };
            let [to] = &parsed[..] else { return Err("it needs one value".into()) };
            Ok(Some(compare(op, to)?.text))
        };
        all.extend(one().map_err(|reason| (reason, original.clone()))?);
    }
    let condition = match &all[..] {
        [] => None,
        [one] => Some(one.clone()),
        many => Some(many.iter().map(|f| format!("({f})")).collect::<Vec<_>>().join(" && ")),
    };
    Ok((condition, top))
}

pub(crate) fn group_expressions<'a>(node: Xml<'a>) -> Vec<&'a str> {
    list(node, "Group/GroupExpressions", "GroupExpression")
        .into_iter()
        .filter_map(|n| n.text())
        .collect()
}
