//! Checks a report definition and compiles its expressions, collecting every problem
//! rather than stopping at the first.

use crate::display::{Color, Rect};
use crate::expr::{Expr, Scripts};
use crate::layout::MAX_SERIES;
use crate::model::{self, *};
use crate::text::{Fonts, MONO, SANS, SERIF};
use crate::units::Um;
use rust_decimal::Decimal;
use rust_decimal::prelude::FromPrimitive;
use std::collections::HashSet;
use std::sync::Arc;

/// Something wrong with a report definition.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Problem {
    /// The component or dataset at fault. Empty for the report as a whole.
    pub component: String,
    pub message: String,
    /// Position within the expression or script, or 0.
    pub line: usize,
    pub column: usize,
}

pub(crate) enum CProp<T> {
    Fixed(T),
    Expr(Expr),
}

pub(crate) struct CReport {
    pub header: Vec<CItem>,
    pub body: Vec<CItem>,
    pub footer: Vec<CItem>,
}

pub(crate) struct CItem {
    pub name: Arc<str>,
    pub rect: Rect,
    pub visible: CProp<bool>,
    pub new_page: bool,
    pub kind: CKind,
}

pub(crate) enum CKind {
    Text(Box<CText>),
    Line { thickness: Um, color: CProp<Color> },
    Rectangle(Box<CRectangle>),
    Image { source: CProp<Arc<str>>, fit: Fit },
    Barcode { value: CProp<Arc<str>>, symbology: Symbology },
    Chart(Box<CChart>),
    Tablix(Box<CTablix>),
    Subreport(CSubreport),
}

pub(crate) struct CSubreport {
    pub report: String,
    pub parameters: Vec<(String, CProp<Arc<str>>)>,
}

pub(crate) struct CText {
    /// At least one. What a part does not say about its look comes from `style`.
    pub parts: Vec<CPart>,
    pub style: CStyle,
}

pub(crate) struct CPart {
    pub text: CProp<Arc<str>>,
    pub format: Arc<str>,
    pub family: Option<Arc<str>>,
    pub size: Option<CProp<f32>>,
    pub bold: Option<CProp<bool>>,
    pub italic: Option<CProp<bool>>,
    pub color: Option<CProp<Color>>,
}

pub(crate) type CBorders = [Option<(Um, CProp<Color>)>; 4];

pub(crate) struct CStyle {
    pub family: Arc<str>,
    pub size: CProp<f32>,
    pub bold: CProp<bool>,
    pub italic: CProp<bool>,
    pub color: CProp<Color>,
    pub background: Option<CProp<Color>>,
    pub align: Align,
    pub valign: VAlign,
    pub padding: Um,
    pub border: CBorders,
}

pub(crate) struct CRectangle {
    pub background: Option<CProp<Color>>,
    pub border: CBorders,
    pub items: Vec<CItem>,
}

pub(crate) struct CChart {
    pub dataset: String,
    pub filter: Option<Expr>,
    pub form: ChartForm,
    pub category: CGroup,
    pub category_format: String,
    pub series: Option<CGroup>,
    pub values: Vec<(Expr, Arc<str>)>,
    pub format: String,
    pub title: CProp<Arc<str>>,
    pub legend: Legend,
    pub stacked: bool,
    pub show_values: bool,
    pub other_label: Arc<str>,
    pub colors: Vec<Color>,
    /// Hundredths of a point.
    pub text_size: u32,
    pub no_rows_text: Option<Arc<str>>,
}

pub(crate) struct CTablix {
    pub dataset: String,
    pub filter: Option<Expr>,
    pub top: Option<CTop>,
    pub columns: Vec<Um>,
    pub rows: Vec<CRow>,
    pub row_members: Vec<CMember>,
    pub column_members: Vec<CMember>,
    pub row_header_widths: Vec<Um>,
    pub column_header_heights: Vec<Um>,
    pub corner: CCell,
    pub no_rows_text: Option<Arc<str>>,
    /// Whether a page may start at body column `i`: false inside a column span.
    pub can_break_before: Vec<bool>,
}

pub(crate) struct CRow {
    pub height: Um,
    pub cells: Vec<CCell>,
}

pub(crate) struct CCell {
    pub name: Arc<str>,
    pub span: usize,
    pub content: Option<CKind>,
}

pub(crate) struct CMember {
    pub name: Arc<str>,
    pub group: Option<CGroup>,
    pub header: Option<CCell>,
    pub children: Vec<CMember>,
    pub visible: Option<CProp<bool>>,
    pub repeat: bool,
    pub keep_together: bool,
    pub page_break: PageBreak,
    /// For a leaf, its body row or column.
    pub leaf: Option<usize>,
    /// Static rows with a group after them: they must not be stranded at the end of a page.
    pub leads: bool,
    /// Header levels below this member.
    pub header_levels_below: usize,
}

pub(crate) struct CGroup {
    pub name: String,
    pub by: Vec<Expr>,
    pub sort: Vec<(Expr, bool)>,
    pub filter: Option<Expr>,
    pub top: Option<CTop>,
}

pub(crate) struct CTop {
    pub by: Expr,
    pub count: CProp<Decimal>,
    pub percent: bool,
    pub smallest: bool,
}

pub(crate) fn compile(
    report: &Report,
    scripts: &mut Scripts,
    fonts: &Fonts,
) -> Result<CReport, Vec<Problem>> {
    let mut c = Compiler {
        report,
        scripts,
        fonts,
        problems: Vec::new(),
        names: HashSet::new(),
        in_page_section: false,
        around: Vec::new(),
    };
    c.report_settings();
    for d in &report.datasets {
        let transform = d.transform.as_deref().filter(|t| !t.trim().is_empty());
        if let Some(Err(e)) = transform.map(|t| c.scripts.check_transform(t)) {
            c.problems.push(Problem {
                component: format!("{}, transform", d.name),
                message: e.message,
                line: e.line,
                column: e.column,
            });
        }
    }
    let body = c.items(&report.body.items, Place::Body);
    c.no_new_pages(&report.page_header.items);
    c.no_new_pages(&report.page_footer.items);
    c.in_page_section = true;
    let header = c.items(&report.page_header.items, Place::Page);
    let footer = c.items(&report.page_footer.items, Place::Page);
    if c.problems.is_empty() { Ok(CReport { header, body, footer }) } else { Err(c.problems) }
}

/// Decides what may be nested where.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Body,
    Cell,
    /// Page sections, which cannot hold a tablix.
    Page,
}

struct Compiler<'a> {
    report: &'a Report,
    scripts: &'a mut Scripts,
    fonts: &'a Fonts,
    problems: Vec<Problem>,
    names: HashSet<String>,
    in_page_section: bool,
    /// The groups of the tables around what is being compiled.
    around: Vec<String>,
}

impl Compiler<'_> {
    fn problem(&mut self, component: &str, message: impl Into<String>) {
        self.problems.push(Problem {
            component: component.into(),
            message: message.into(),
            line: 0,
            column: 0,
        });
    }

    fn report_settings(&mut self) {
        let r = self.report;
        if r.schema_version == 0 || r.schema_version > SCHEMA_VERSION {
            self.problem("", format!("schema version {} is not supported", r.schema_version));
        }
        let p = &r.page;
        let margins = [p.margin_top, p.margin_right, p.margin_bottom, p.margin_left];
        let sections = [r.page_header.height, r.page_footer.height, r.body.height];
        if margins.iter().chain(&sections).any(|u| *u < Um::ZERO) {
            self.problem("", "margins and section heights cannot be negative");
        }
        let width = p.width - p.margin_left - p.margin_right;
        let height =
            p.height - p.margin_top - p.margin_bottom - r.page_header.height - r.page_footer.height;
        if width < Um::mm(10) || height < Um::mm(10) {
            self.problem("", "the margins, header and footer leave no room for the body");
        }
        if p.width > Um::mm(5000) || p.height > Um::mm(5000) {
            self.problem("", "the page is larger than 5 metres");
        }
        let mut seen = HashSet::new();
        for d in &r.datasets {
            if !seen.insert(&d.name) {
                self.problem(&d.name, "two datasets have this name");
            }
        }
    }

    fn expr(&mut self, component: &str, property: &str, source: &str) -> Option<Expr> {
        match self.scripts.compile(source, self.in_page_section) {
            Ok(expr) => Some(expr),
            Err(e) => {
                self.problems.push(Problem {
                    component: component.into(),
                    message: format!("{property}: {}", e.message),
                    line: e.line,
                    column: e.column,
                });
                None
            }
        }
    }

    fn prop<T: Clone>(
        &mut self,
        component: &str,
        property: &str,
        prop: &Prop<T>,
        fallback: T,
    ) -> CProp<T> {
        match prop {
            Prop::Literal(value) => CProp::Fixed(value.clone()),
            Prop::Expr(source) => match source.strip_prefix('=') {
                Some(source) => self
                    .expr(component, property, source)
                    .map_or(CProp::Fixed(fallback), CProp::Expr),
                None => {
                    self.problem(component, format!("{property}: \"{source}\" is not valid"));
                    CProp::Fixed(fallback)
                }
            },
        }
    }

    fn text_prop(&mut self, component: &str, property: &str, text: &str) -> CProp<Arc<str>> {
        match text.strip_prefix('=') {
            Some(source) => self
                .expr(component, property, source)
                .map_or_else(|| CProp::Fixed("".into()), CProp::Expr),
            None => CProp::Fixed(text.into()),
        }
    }

    fn color(&mut self, component: &str, property: &str, text: &str) -> CProp<Color> {
        if let Some(source) = text.strip_prefix('=') {
            return self
                .expr(component, property, source)
                .map_or(CProp::Fixed(Color::default()), CProp::Expr);
        }
        CProp::Fixed(Color::parse(text).unwrap_or_else(|| {
            self.problem(component, format!("{property}: \"{text}\" is not a colour"));
            Color::default()
        }))
    }

    fn borders(&mut self, component: &str, borders: &Borders) -> CBorders {
        [&borders.top, &borders.right, &borders.bottom, &borders.left].map(|b| {
            let b = b.as_ref()?;
            Some((b.width, self.color(component, "border colour", &b.color)))
        })
    }

    fn family(&mut self, component: &str, font: &FontFamily) -> Arc<str> {
        match font {
            FontFamily::Sans => SANS,
            FontFamily::Serif => SERIF,
            FontFamily::Mono => MONO,
            FontFamily::Named(name) => {
                if !self.fonts.has(name) {
                    self.problem(component, format!("the font \"{name}\" is not installed"));
                }
                name
            }
        }
        .into()
    }

    fn size(&mut self, component: &str, size: &Prop<f32>) -> CProp<f32> {
        if matches!(size, Prop::Literal(size) if !(1.0..=500.0).contains(size)) {
            self.problem(component, "the font size must be between 1 and 500");
        }
        self.prop(component, "font size", size, 9.0)
    }

    fn text(&mut self, name: &str, t: &TextBox) -> CText {
        if !t.parts.is_empty() && (!t.text.is_empty() || t.format.is_some()) {
            self.problem(name, "a text made of parts has no text or format besides them");
        }
        let whole = TextPart { text: t.text.clone(), format: t.format.clone(), ..<_>::default() };
        let parts = if t.parts.is_empty() { std::slice::from_ref(&whole) } else { &t.parts };
        let part = |p: &TextPart| CPart {
            text: self.text_prop(name, "text", &p.text),
            format: p.format.as_deref().unwrap_or_default().into(),
            family: p.font.as_ref().map(|f| self.family(name, f)),
            size: p.size.as_ref().map(|s| self.size(name, s)),
            bold: p.bold.as_ref().map(|b| self.prop(name, "bold", b, false)),
            italic: p.italic.as_ref().map(|i| self.prop(name, "italic", i, false)),
            color: p.color.as_ref().map(|c| self.color(name, "colour", c)),
        };
        CText { parts: parts.iter().map(part).collect(), style: self.style(name, &t.style) }
    }

    fn style(&mut self, component: &str, style: &Style) -> CStyle {
        CStyle {
            family: self.family(component, &style.font),
            size: self.size(component, &style.size),
            bold: self.prop(component, "bold", &style.bold, false),
            italic: self.prop(component, "italic", &style.italic, false),
            color: self.color(component, "colour", &style.color),
            background: style.background.as_ref().map(|b| self.color(component, "background", b)),
            align: style.align,
            valign: style.valign,
            padding: style.padding.max(Um::ZERO),
            border: self.borders(component, &style.border),
        }
    }

    fn items(&mut self, items: &[Item], place: Place) -> Vec<CItem> {
        items.iter().map(|item| self.item(item, place)).collect()
    }

    fn no_new_pages(&mut self, items: &[Item]) {
        for item in items.iter().filter(|i| i.new_page) {
            self.problem(&item.name, "only a component directly in the body can start a new page");
        }
    }

    fn item(&mut self, item: &Item, place: Place) -> CItem {
        let name = &item.name;
        if name.is_empty() {
            self.problem("", "a component has no name");
        } else if !self.names.insert(name.clone()) {
            self.problem(name, "two components have this name");
        }
        if [item.x, item.y, item.width, item.height].iter().any(|u| *u < Um::ZERO) {
            self.problem(name, "position and size cannot be negative");
        }
        CItem {
            name: name.as_str().into(),
            rect: Rect::new(item.x, item.y, item.width, item.height),
            visible: self.prop(name, "visible", &item.visible, true),
            new_page: item.new_page,
            kind: self.kind(name, &item.kind, place),
        }
    }

    fn kind(&mut self, name: &str, kind: &ItemKind, place: Place) -> CKind {
        match kind {
            ItemKind::Text(t) => CKind::Text(Box::new(self.text(name, t))),
            ItemKind::Line(l) => {
                CKind::Line { thickness: l.thickness, color: self.color(name, "colour", &l.color) }
            }
            ItemKind::Rectangle(r) => {
                self.no_new_pages(&r.items);
                CKind::Rectangle(Box::new(CRectangle {
                    background: r.background.as_ref().map(|b| self.color(name, "background", b)),
                    border: self.borders(name, &r.border),
                    items: self.items(&r.items, place),
                }))
            }
            ItemKind::Image(i) => {
                CKind::Image { source: self.text_prop(name, "source", &i.source), fit: i.fit }
            }
            ItemKind::Barcode(b) => CKind::Barcode {
                value: self.text_prop(name, "value", &b.value),
                symbology: b.symbology,
            },
            ItemKind::Chart(c) => {
                if self.in_page_section {
                    self.problem(name, "a chart cannot be in a page header or footer");
                }
                CKind::Chart(Box::new(self.chart(name, c)))
            }
            ItemKind::Tablix(t) => {
                if place == Place::Page {
                    self.problem(name, "a table cannot be in a page header or footer");
                }
                CKind::Tablix(Box::new(self.tablix(name, t)))
            }
            ItemKind::Subreport(s) => {
                if place == Place::Page {
                    self.problem(name, "a report cannot be in a page header or footer");
                }
                if s.report.is_empty() {
                    self.problem(name, "no report has been chosen");
                }
                let value = |(key, value): (&String, &String)| {
                    (key.clone(), self.text_prop(name, key, value))
                };
                CKind::Subreport(CSubreport {
                    report: s.report.clone(),
                    parameters: s.parameters.iter().map(value).collect(),
                })
            }
        }
    }

    fn cell(&mut self, name: String, cell: &Cell) -> CCell {
        if matches!(cell.content, Some(ItemKind::Line(_))) {
            self.problem(&name, "a cell cannot hold a line; use a border");
        }
        if matches!(cell.content, Some(ItemKind::Chart(_))) {
            self.problem(&name, "a chart in a cell needs a rectangle around it");
        }
        CCell {
            span: cell.col_span.max(1),
            content: cell.content.as_ref().map(|k| self.kind(&name, k, Place::Cell)),
            name: name.into(),
        }
    }

    fn dataset(&mut self, name: &str, dataset: &str) {
        if !self.report.datasets.iter().any(|d| d.name == dataset) {
            self.problem(name, format!("there is no dataset \"{dataset}\""));
        }
    }

    fn filter(&mut self, name: &str, filter: &Option<String>) -> Option<Expr> {
        let filter = filter.as_ref()?;
        self.expr(name, "filter", bare(filter))
    }

    fn top(&mut self, name: &str, top: &Option<Top>) -> Option<CTop> {
        let top = top.as_ref()?;
        let count = match &top.count {
            Prop::Literal(n) => {
                let count = Decimal::from_f64(*n).filter(|n| !n.is_sign_negative());
                if count.is_none() {
                    self.problem(name, "how many to keep cannot be negative");
                }
                Prop::Literal(count.unwrap_or_default())
            }
            Prop::Expr(source) => Prop::Expr(source.clone()),
        };
        Some(CTop {
            by: self.expr(name, "the largest by", bare(&top.by))?,
            count: self.prop(name, "how many to keep", &count, Decimal::ZERO),
            percent: top.percent,
            smallest: top.smallest,
        })
    }

    fn chart(&mut self, name: &str, c: &Chart) -> CChart {
        self.dataset(name, &c.dataset);
        if c.values.is_empty() {
            self.problem(name, "a chart needs a value to draw");
        }
        if c.values.len() > MAX_SERIES {
            self.problem(name, format!("a chart can show at most {MAX_SERIES} values"));
        }
        if c.values.len() > 1 && c.series.is_some() {
            self.problem(name, "a chart with several values cannot also be split into series");
        }
        if c.form == ChartForm::Pie && (c.values.len() > 1 || c.series.is_some()) {
            self.problem(name, "a pie shows one value and no series");
        }
        if !(1.0..=100.0).contains(&c.text_size) {
            self.problem(name, "the text size must be between 1 and 100");
        }
        let mut colors = Vec::with_capacity(c.colors.len());
        for text in &c.colors {
            match Color::parse(text) {
                Some(color) => colors.push(color),
                None => self.problem(name, format!("\"{text}\" is not a colour")),
            }
        }
        let mut group = |property: &str, by: &str, sort: &[Sort]| CGroup {
            name: String::new(),
            by: self.expr(name, property, bare(by)).into_iter().collect(),
            sort: sort
                .iter()
                .filter_map(|s| Some((self.expr(name, "sort by", bare(&s.by))?, s.descending)))
                .collect(),
            filter: None,
            top: None,
        };
        let mut category = group("category", &c.category, &c.sort);
        let series = c.series.as_ref().map(|s| {
            // Sorted, so that a colour stays with its series when the data changes order.
            let sort = Sort { by: s.clone(), descending: false };
            group("series", s, std::slice::from_ref(&sort))
        });
        category.filter = self.filter(name, &c.category_filter);
        category.top = self.top(name, &c.top);
        CChart {
            dataset: c.dataset.clone(),
            filter: self.filter(name, &c.filter),
            form: c.form,
            category,
            category_format: c.category_format.clone().unwrap_or_default(),
            series,
            values: c
                .values
                .iter()
                .filter_map(|v| {
                    let expr = self.expr(name, "value", bare(&v.value))?;
                    Some((expr, v.label.as_str().into()))
                })
                .collect(),
            format: c.format.clone().unwrap_or_default(),
            title: self.text_prop(name, "title", &c.title),
            legend: c.legend,
            stacked: c.stacked,
            show_values: c.show_values,
            other_label: c.other_label.as_str().into(),
            colors,
            text_size: (c.text_size * 100.0).round() as u32,
            no_rows_text: c.no_rows_text.as_deref().map(Into::into),
        }
    }

    fn tablix(&mut self, name: &str, t: &Tablix) -> CTablix {
        self.dataset(name, &t.dataset);
        if t.columns.is_empty() || t.rows.is_empty() {
            self.problem(name, "a table needs at least one row and one column");
        }
        if t.columns.iter().chain(&t.row_header_widths).any(|w| *w < Um(1000)) {
            self.problem(name, "columns must be at least 1 mm wide");
        }
        let heights = t.rows.iter().map(|r| &r.height).chain(&t.column_header_heights);
        if heights.into_iter().any(|h| *h < Um::ZERO) {
            self.problem(name, "row heights cannot be negative");
        }

        let static_columns = vec![Member::default(); t.columns.len()];
        let columns = if t.column_groups.is_empty() { &static_columns } else { &t.column_groups };
        let mut groups = HashSet::new();
        let row_members =
            self.members(name, "row", &t.row_groups, t.row_header_widths.len(), &mut groups);
        let column_members =
            self.members(name, "column", columns, t.column_header_heights.len(), &mut groups);
        for (what, members, expected) in
            [("row", &row_members, t.rows.len()), ("column", &column_members, t.columns.len())]
        {
            let found = leaves(members);
            if found != expected {
                self.problem(
                    name,
                    format!(
                        "the {what} groups describe {found} {what}s but the table has {expected}"
                    ),
                );
            }
        }

        let before = self.around.len();
        self.around.extend(groups);
        // A span is only meaningful over columns that always sit next to each other.
        let static_leaf: Vec<bool> = static_leaves(&column_members, false);
        let mut can_break_before = vec![true; t.columns.len()];
        let mut rows = Vec::with_capacity(t.rows.len());
        for (r, row) in t.rows.iter().enumerate() {
            if row.cells.len() != t.columns.len() {
                self.problem(
                    name,
                    format!(
                        "row {} has {} cells for {} columns",
                        r + 1,
                        row.cells.len(),
                        t.columns.len()
                    ),
                );
            }
            let mut cells = Vec::with_capacity(row.cells.len());
            for (i, cell) in row.cells.iter().enumerate() {
                let label = format!("{name}, row {}, column {}", r + 1, i + 1);
                let span = i..(i + cell.col_span.max(1));
                if span.len() > 1 {
                    let fits = span.end <= t.columns.len();
                    if !fits || !span.clone().all(|c| static_leaf.get(c) == Some(&true)) {
                        self.problem(&label, "a cell can only span ordinary columns of the table");
                    } else {
                        can_break_before[i + 1..span.end].fill(false);
                    }
                }
                cells.push(self.cell(label, cell));
            }
            rows.push(CRow { height: row.height, cells });
        }
        self.around.truncate(before);

        CTablix {
            dataset: t.dataset.clone(),
            filter: self.filter(name, &t.filter),
            top: self.top(name, &t.top),
            columns: t.columns.clone(),
            rows,
            row_members,
            column_members,
            row_header_widths: t.row_header_widths.clone(),
            column_header_heights: t.column_header_heights.clone(),
            corner: self.cell(format!("{name}, corner"), &t.corner),
            no_rows_text: t.no_rows_text.as_deref().map(Into::into),
            can_break_before,
        }
    }

    fn members(
        &mut self,
        tablix: &str,
        axis: &str,
        members: &[Member],
        header_levels: usize,
        groups: &mut HashSet<String>,
    ) -> Vec<CMember> {
        let mut next_leaf = 0;
        let compiled = self.member_level(tablix, axis, members, groups, &mut next_leaf, false);
        if compiled
            .iter()
            .any(|m| m.header_levels_below + usize::from(m.header.is_some()) > header_levels)
        {
            self.problem(
                tablix,
                format!("the {axis} headers need more than {header_levels} levels"),
            );
        }
        compiled
    }

    fn member_level(
        &mut self,
        tablix: &str,
        axis: &str,
        members: &[Member],
        groups: &mut HashSet<String>,
        next_leaf: &mut usize,
        // Rows inside a repeated member repeat with it.
        repeat: bool,
    ) -> Vec<CMember> {
        let mut out = Vec::with_capacity(members.len());
        for (i, m) in members.iter().enumerate() {
            let repeat = m.repeat || repeat;
            let label = match &m.group {
                Some(g) => format!("{tablix}, group {}", g.name),
                None => format!("{tablix}, {axis} {}", *next_leaf + 1),
            };
            let group = m.group.as_ref().map(|g| self.group(&label, g, groups));
            if m.repeat && (axis == "column" || contains_group(m)) {
                self.problem(&label, "only ordinary rows can repeat on each page");
            }
            let leaf = m.children.is_empty().then(|| {
                *next_leaf += 1;
                *next_leaf - 1
            });
            let children = self.member_level(tablix, axis, &m.children, groups, next_leaf, repeat);
            let below = children
                .iter()
                .map(|c| c.header_levels_below + usize::from(c.header.is_some()))
                .max()
                .unwrap_or(0);
            out.push(CMember {
                group,
                header: m.header.as_ref().map(|h| self.cell(format!("{label}, header"), h)),
                children,
                visible: m.visible.as_ref().map(|v| self.prop(&label, "visible", v, true)),
                repeat,
                keep_together: m.keep_together,
                page_break: m.page_break,
                leaf,
                leads: !contains_group(m) && members[i + 1..].iter().any(contains_group),
                header_levels_below: below,
                name: label.into(),
            });
        }
        out
    }

    fn group(&mut self, label: &str, g: &model::Group, seen: &mut HashSet<String>) -> CGroup {
        if g.name.is_empty() || !seen.insert(g.name.clone()) {
            self.problem(label, "each group needs its own name");
        }
        if self.around.contains(&g.name) {
            self.problem(label, "a group of the table around this one has the same name");
        }
        if self.report.datasets.iter().any(|d| d.name == g.name) {
            self.problem(label, "a group cannot have the same name as a dataset");
        }
        CGroup {
            name: g.name.clone(),
            by: g.by.iter().filter_map(|e| self.expr(label, "group by", bare(e))).collect(),
            sort: g
                .sort
                .iter()
                .filter_map(|s| Some((self.expr(label, "sort by", bare(&s.by))?, s.descending)))
                .collect(),
            filter: self.filter(label, &g.filter),
            top: self.top(label, &g.top),
        }
    }
}

/// Grouping and filter expressions may be written with or without the `=`.
fn bare(source: &str) -> &str {
    source.strip_prefix('=').unwrap_or(source)
}

fn contains_group(m: &Member) -> bool {
    m.group.is_some() || m.children.iter().any(contains_group)
}

fn leaves(members: &[CMember]) -> usize {
    members.iter().map(|m| if m.leaf.is_some() { 1 } else { leaves(&m.children) }).sum()
}

fn static_leaves(members: &[CMember], inside_group: bool) -> Vec<bool> {
    let mut out = Vec::new();
    for m in members {
        let dynamic = inside_group || m.group.is_some();
        if m.leaf.is_some() {
            out.push(!dynamic);
        } else {
            out.extend(static_leaves(&m.children, dynamic));
        }
    }
    out
}
