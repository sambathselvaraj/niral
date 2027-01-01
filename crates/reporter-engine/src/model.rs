//! The saved report definition. These types are the file format, so changes to them
//! must stay readable for existing reports or raise [`SCHEMA_VERSION`].

use crate::units::Um;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const SCHEMA_VERSION: u32 = 1;

/// A property that is either a fixed value or an `=expression` evaluated per instance.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Prop<T> {
    Literal(T),
    Expr(String),
}

impl<T> From<T> for Prop<T> {
    fn from(value: T) -> Self {
        Prop::Literal(value)
    }
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub schema_version: u32,
    pub name: String,
    #[serde(default)]
    pub page: PageSetup,
    #[serde(default)]
    pub locale: LocaleSettings,
    #[serde(default)]
    pub parameters: Vec<Parameter>,
    #[serde(default)]
    pub datasets: Vec<Dataset>,
    /// Functions callable from any expression.
    #[serde(default)]
    pub script: String,
    /// Script that makes the whole report. The parameters, datasets and settings here are then
    /// what its top level declared, and its `layout` function fills the page on every run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "types", ts(optional))]
    pub design: Option<String>,
    #[serde(default)]
    pub page_header: Section,
    pub body: Section,
    #[serde(default)]
    pub page_footer: Section,
    /// The reports in this one whose hidden parameters it may set, by id. The server writes this
    /// when it saves, and nothing else may.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "types", ts(skip))]
    pub trusted: Vec<String>,
}

impl Report {
    /// The source of every image, fixed or an expression.
    pub fn image_sources(&self) -> Vec<&str> {
        let mut found = Vec::new();
        self.each_kind(&mut |kind| {
            if let ItemKind::Image(image) = kind {
                found.push(image.source.as_str());
            }
        });
        found
    }

    /// Every place where another report is shown.
    pub fn subreports(&self) -> Vec<&Subreport> {
        let mut found = Vec::new();
        self.each_kind(&mut |kind| {
            if let ItemKind::Subreport(s) = kind {
                found.push(s);
            }
        });
        found
    }

    fn each_kind<'a>(&'a self, visit: &mut dyn FnMut(&'a ItemKind)) {
        for section in [&self.page_header, &self.body, &self.page_footer] {
            section.items.iter().for_each(|i| i.kind.each(visit));
        }
    }
}

/// How a string says that it is an expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    /// With a leading `=`. Anything else is a fixed value.
    Marked,
    /// It is never anything else. The `=` can be left out.
    Always,
}

type Visit<'a> = dyn FnMut(Slot, &mut String) + 'a;

fn prop<T>(prop: &mut Prop<T>, visit: &mut Visit) {
    if let Prop::Expr(source) = prop {
        visit(Slot::Marked, source);
    }
}

impl Item {
    /// Whether another report is somewhere in it.
    pub fn shows_reports(&self) -> bool {
        let mut found = false;
        self.kind.each(&mut |kind| found |= matches!(kind, ItemKind::Subreport(_)));
        found
    }

    /// Every string in it that can hold an expression.
    pub(crate) fn expressions(&mut self, visit: &mut Visit) {
        prop(&mut self.visible, visit);
        self.kind.expressions(visit);
    }
}

impl Style {
    fn expressions(&mut self, visit: &mut Visit) {
        prop(&mut self.size, visit);
        prop(&mut self.bold, visit);
        prop(&mut self.italic, visit);
        visit(Slot::Marked, &mut self.color);
        self.background.iter_mut().for_each(|b| visit(Slot::Marked, b));
        self.border.expressions(visit);
    }
}

impl TextPart {
    fn expressions(&mut self, visit: &mut Visit) {
        visit(Slot::Marked, &mut self.text);
        self.size.iter_mut().for_each(|p| prop(p, visit));
        self.bold.iter_mut().chain(&mut self.italic).for_each(|p| prop(p, visit));
        self.color.iter_mut().for_each(|c| visit(Slot::Marked, c));
    }
}

impl Borders {
    fn expressions(&mut self, visit: &mut Visit) {
        for border in [&mut self.top, &mut self.right, &mut self.bottom, &mut self.left] {
            border.iter_mut().for_each(|b| visit(Slot::Marked, &mut b.color));
        }
    }
}

impl Cell {
    fn expressions(&mut self, visit: &mut Visit) {
        self.content.iter_mut().for_each(|k| k.expressions(visit));
    }
}

impl Member {
    fn expressions(&mut self, visit: &mut Visit) {
        if let Some(group) = &mut self.group {
            group.by.iter_mut().for_each(|by| visit(Slot::Always, by));
            group.sort.iter_mut().for_each(|s| visit(Slot::Always, &mut s.by));
            group.filter.iter_mut().for_each(|f| visit(Slot::Always, f));
            group.top.iter_mut().for_each(|t| t.expressions(visit));
        }
        self.visible.iter_mut().for_each(|v| prop(v, visit));
        self.header.iter_mut().for_each(|c| c.expressions(visit));
        self.children.iter_mut().for_each(|m| m.expressions(visit));
    }
}

impl Top {
    fn expressions(&mut self, visit: &mut Visit) {
        visit(Slot::Always, &mut self.by);
        prop(&mut self.count, visit);
    }
}

impl ItemKind {
    fn expressions(&mut self, visit: &mut Visit) {
        match self {
            ItemKind::Text(t) => {
                visit(Slot::Marked, &mut t.text);
                t.parts.iter_mut().for_each(|p| p.expressions(visit));
                t.style.expressions(visit);
            }
            ItemKind::Line(l) => visit(Slot::Marked, &mut l.color),
            ItemKind::Rectangle(r) => {
                r.background.iter_mut().for_each(|b| visit(Slot::Marked, b));
                r.border.expressions(visit);
                r.items.iter_mut().for_each(|i| i.expressions(visit));
            }
            ItemKind::Image(i) => visit(Slot::Marked, &mut i.source),
            ItemKind::Barcode(b) => visit(Slot::Marked, &mut b.value),
            ItemKind::Subreport(s) => {
                s.parameters.values_mut().for_each(|v| visit(Slot::Marked, v));
            }
            ItemKind::Chart(c) => {
                visit(Slot::Marked, &mut c.title);
                visit(Slot::Always, &mut c.category);
                let all = c.filter.iter_mut().chain(&mut c.category_filter).chain(&mut c.series);
                all.for_each(|e| visit(Slot::Always, e));
                c.top.iter_mut().for_each(|t| t.expressions(visit));
                c.sort.iter_mut().for_each(|s| visit(Slot::Always, &mut s.by));
                c.values.iter_mut().for_each(|v| visit(Slot::Always, &mut v.value));
            }
            ItemKind::Tablix(t) => {
                t.filter.iter_mut().for_each(|f| visit(Slot::Always, f));
                t.top.iter_mut().for_each(|t| t.expressions(visit));
                t.corner.expressions(visit);
                t.rows.iter_mut().flat_map(|r| &mut r.cells).for_each(|c| c.expressions(visit));
                let members = t.row_groups.iter_mut().chain(&mut t.column_groups);
                members.for_each(|m| m.expressions(visit));
            }
        }
    }

    /// This and everything in it.
    fn each<'a>(&'a self, visit: &mut dyn FnMut(&'a ItemKind)) {
        fn member<'a>(m: &'a Member, visit: &mut dyn FnMut(&'a ItemKind)) {
            m.header.iter().for_each(|c| cell(c, visit));
            m.children.iter().for_each(|c| member(c, visit));
        }
        fn cell<'a>(c: &'a Cell, visit: &mut dyn FnMut(&'a ItemKind)) {
            c.content.iter().for_each(|k| k.each(visit));
        }
        visit(self);
        match self {
            ItemKind::Rectangle(r) => r.items.iter().for_each(|i| i.kind.each(visit)),
            ItemKind::Tablix(t) => {
                cell(&t.corner, visit);
                t.rows.iter().flat_map(|r| &r.cells).for_each(|c| cell(c, visit));
                t.row_groups.iter().chain(&t.column_groups).for_each(|m| member(m, visit));
            }
            _ => {}
        }
    }
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PageSetup {
    pub width: Um,
    pub height: Um,
    pub margin_top: Um,
    pub margin_right: Um,
    pub margin_bottom: Um,
    pub margin_left: Um,
}

impl Default for PageSetup {
    fn default() -> Self {
        PageSetup {
            width: Um::mm(210),
            height: Um::mm(297),
            margin_top: Um::mm(15),
            margin_right: Um::mm(15),
            margin_bottom: Um::mm(15),
            margin_left: Um::mm(15),
        }
    }
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LocaleSettings {
    pub language: String,
    pub currency: String,
    pub time_zone: String,
}

impl Default for LocaleSettings {
    fn default() -> Self {
        LocaleSettings { language: "en-US".into(), currency: "USD".into(), time_zone: "UTC".into() }
    }
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataType {
    Text,
    Integer,
    Decimal,
    Boolean,
    Date,
    DateTime,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    pub name: String,
    #[serde(default)]
    pub label: String,
    #[serde(rename = "type")]
    pub data_type: DataType,
    #[serde(default)]
    pub multi: bool,
    #[serde(default)]
    pub required: bool,
    /// A value, a list if `multi`, or an `=expression` such as `=today()`.
    #[serde(default)]
    pub default: Option<serde_json::Value>,
    /// Where the value to start with is read from, in place of `default`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "types", ts(optional))]
    pub default_from: Option<DefaultFrom>,
    #[serde(default)]
    pub options: Option<Options>,
    /// Not asked. Only people who can change the report can give it another value.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "types", ts(optional, as = "Option<bool>"))]
    pub hidden: bool,
}

/// The first value in a column of a dataset, or all of them if the parameter takes several. Like
/// one for choices, the dataset can use the parameters before this one.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefaultFrom {
    pub dataset: String,
    pub value: String,
}

/// The pick list of a parameter. Only listed values are accepted.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum Options {
    List {
        items: Vec<OptionItem>,
    },
    /// Read from a dataset, which can use the parameters before this one.
    Dataset {
        dataset: String,
        value: String,
        label: String,
    },
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OptionItem {
    pub value: serde_json::Value,
    pub label: String,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dataset {
    pub name: String,
    /// `None` when the caller supplies the data, as the command line does.
    #[serde(default)]
    pub source: Option<Source>,
    /// Column types that replace whatever the source reports.
    #[serde(default)]
    pub column_types: Vec<ColumnType>,
    /// Script that receives `rows` and returns the rows to report on.
    #[serde(default)]
    pub transform: Option<String>,
}

/// Where a dataset comes from. Connections, files and shared datasets are named by id.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Source {
    Shared {
        id: String,
    },
    Query {
        connection: String,
        /// Refers to report parameters as `:name`.
        sql: String,
    },
    /// Chosen from lists instead of written. The server writes the SQL on every run.
    Tables(TableQuery),
    File {
        id: String,
        /// Worksheet name. The first sheet if absent.
        #[serde(default)]
        sheet: Option<String>,
        /// For JSON, the dotted path to the list of rows.
        #[serde(default)]
        path: Option<String>,
    },
    Manual {
        columns: Vec<ColumnType>,
        rows: Vec<Vec<serde_json::Value>>,
    },
}

/// Rows from one table and those linked to it.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TableQuery {
    pub connection: String,
    /// The first one has no join. Each other joins one before it.
    pub tables: Vec<TableUse>,
    pub columns: Vec<PickedColumn>,
    #[serde(default)]
    pub filters: Vec<Filter>,
    /// One matching filter is enough.
    #[serde(default)]
    pub any: bool,
    #[serde(default)]
    pub sort: Vec<SortColumn>,
    /// Leaves out rows that repeat an earlier one.
    #[serde(default)]
    pub distinct: bool,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TableUse {
    /// Names this use of the table in the rest of the query, as a table can be used twice.
    pub id: String,
    #[serde(default)]
    pub schema: Option<String>,
    pub name: String,
    #[serde(default)]
    pub join: Option<Join>,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Join {
    /// Leaves out rows without a match, instead of leaving their columns empty.
    #[serde(default)]
    pub required: bool,
    pub on: Vec<JoinPair>,
}

/// `column` of the joined table equals `to`.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JoinPair {
    pub column: String,
    pub to: ColumnRef,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColumnRef {
    /// The `id` of a table in the query.
    pub table: String,
    pub column: String,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PickedColumn {
    #[serde(flatten)]
    pub from: ColumnRef,
    /// What reports call it. Kept when tables are added, so that reports go on working.
    pub name: String,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SortColumn {
    #[serde(flatten)]
    pub by: ColumnRef,
    #[serde(default)]
    pub descending: bool,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    #[serde(flatten)]
    pub of: ColumnRef,
    /// What the column holds.
    #[serde(rename = "type")]
    pub data_type: DataType,
    /// The column stores a time zone.
    #[serde(default)]
    pub zoned: bool,
    pub test: Test,
    /// Absent for tests that need none.
    #[serde(default)]
    pub value: Option<Operand>,
    /// Leaves the filter out when there is no value, instead of finding nothing.
    #[serde(default)]
    pub optional: bool,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Test {
    Is,
    IsNot,
    OneOf,
    NotOneOf,
    Contains,
    StartsWith,
    MoreThan,
    AtLeast,
    LessThan,
    AtMost,
    Empty,
    NotEmpty,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operand {
    /// The name of a report parameter.
    Parameter(String),
    /// A value, or a list for tests that take several.
    Fixed(serde_json::Value),
}

impl TableQuery {
    /// The report parameters it uses, in order of appearance.
    pub fn parameters(&self) -> Vec<&str> {
        let mut names = Vec::new();
        for filter in &self.filters {
            if let Some(Operand::Parameter(name)) = &filter.value
                && !names.contains(&name.as_str())
            {
                names.push(name);
            }
        }
        names
    }
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColumnType {
    pub name: String,
    #[serde(rename = "type")]
    pub data_type: DataType,
}

/// A page header, page footer or the body. The height is fixed for headers and footers
/// and a minimum for the body.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Section {
    pub height: Um,
    pub items: Vec<Item>,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub name: String,
    #[serde(default)]
    pub x: Um,
    #[serde(default)]
    pub y: Um,
    pub width: Um,
    pub height: Um,
    #[serde(default = "visible_by_default")]
    pub visible: Prop<bool>,
    /// Starts a new page with this and everything designed at or below its top. Only for
    /// components directly in the body.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "types", ts(optional, as = "Option<bool>"))]
    pub new_page: bool,
    #[serde(flatten)]
    pub kind: ItemKind,
}

fn visible_by_default() -> Prop<bool> {
    Prop::Literal(true)
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ItemKind {
    Text(TextBox),
    Line(LineItem),
    Rectangle(Rectangle),
    Image(ImageItem),
    Barcode(Barcode),
    Chart(Box<Chart>),
    Tablix(Box<Tablix>),
    Subreport(Subreport),
}

/// Another report, shown with values from this one.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Subreport {
    /// The id of the report. Its published version is shown.
    pub report: String,
    /// A fixed value or an expression for each of its parameters that gets one.
    pub parameters: BTreeMap<String, String>,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextBox {
    /// Literal text, or an expression when it starts with `=`.
    pub text: String,
    /// For example `N2`, `C2`, `P1`, `d` or `yyyy-MM-dd`.
    pub format: Option<String>,
    /// Texts printed one after another, each with a look of its own, in place of `text`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "types", ts(optional, as = "Option<Vec<TextPart>>"))]
    pub parts: Vec<TextPart>,
    pub style: Style,
}

/// What is not set here comes from the style of the whole text.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[cfg_attr(feature = "types", ts(optional_fields))]
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TextPart {
    /// Like the text of a component. A new line in it starts a new line.
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<FontFamily>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<Prop<f32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bold: Option<Prop<bool>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub italic: Option<Prop<bool>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Style {
    pub font: FontFamily,
    /// Points.
    pub size: Prop<f32>,
    pub bold: Prop<bool>,
    pub italic: Prop<bool>,
    pub color: String,
    pub background: Option<String>,
    pub align: Align,
    pub valign: VAlign,
    pub padding: Um,
    pub border: Borders,
}

impl Default for Style {
    fn default() -> Self {
        Style {
            font: FontFamily::Sans,
            size: Prop::Literal(9.0),
            bold: false.into(),
            italic: false.into(),
            color: "#000000".into(),
            background: None,
            align: Align::Auto,
            valign: VAlign::Top,
            padding: Um(700),
            border: Borders::default(),
        }
    }
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontFamily {
    #[default]
    Sans,
    Serif,
    Mono,
    #[serde(untagged)]
    Named(String),
}

/// `Auto` puts numbers on the right and everything else on the left.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    #[default]
    Auto,
    Left,
    Center,
    Right,
    Justify,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VAlign {
    #[default]
    Top,
    Middle,
    Bottom,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Borders {
    pub top: Option<Border>,
    pub right: Option<Border>,
    pub bottom: Option<Border>,
    pub left: Option<Border>,
}

impl Borders {
    pub fn all(border: Border) -> Self {
        Borders {
            top: Some(border.clone()),
            right: Some(border.clone()),
            bottom: Some(border.clone()),
            left: Some(border),
        }
    }
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Border {
    pub width: Um,
    #[serde(default = "black")]
    pub color: String,
}

fn black() -> String {
    "#000000".into()
}

/// Runs from the top-left corner of the item to its bottom-right corner.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LineItem {
    pub thickness: Um,
    #[serde(default = "black")]
    pub color: String,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rectangle {
    pub background: Option<String>,
    pub border: Borders,
    pub items: Vec<Item>,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImageItem {
    /// An asset name or a `data:` URI, or an expression producing either.
    pub source: String,
    #[serde(default)]
    pub fit: Fit,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    #[default]
    Contain,
    Stretch,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Barcode {
    pub value: String,
    pub symbology: Symbology,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Symbology {
    Code128,
    Code39,
    Ean13,
    Qr,
}

/// Values per category, drawn. Inside a table it covers the rows of the group around it.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chart {
    pub dataset: String,
    #[serde(default)]
    pub filter: Option<String>,
    pub form: ChartForm,
    /// Expression that gives each row its category, without the leading `=`.
    pub category: String,
    #[serde(default)]
    pub category_format: Option<String>,
    /// Leaves out the categories for which it is not true.
    #[serde(default)]
    pub category_filter: Option<String>,
    /// Only the largest or smallest categories.
    #[serde(default)]
    pub top: Option<Top>,
    /// Order of the categories. Empty keeps the order of first appearance.
    #[serde(default)]
    pub sort: Vec<Sort>,
    /// Expression that splits the only entry of `values` into several series.
    #[serde(default)]
    pub series: Option<String>,
    /// What to draw for each category. Several entries make one series each.
    pub values: Vec<ChartValue>,
    #[serde(default)]
    pub format: Option<String>,
    /// Literal text, or an expression when it starts with `=`.
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub legend: Legend,
    /// Bars and columns only: series on top of each other rather than side by side.
    #[serde(default)]
    pub stacked: bool,
    #[serde(default)]
    pub show_values: bool,
    /// Name of what is left when there are more series or slices than colours.
    #[serde(default = "other")]
    pub other_label: String,
    /// Replace the first of the built-in colours.
    #[serde(default)]
    pub colors: Vec<String>,
    /// Size of the text, in points.
    #[serde(default = "chart_text_size")]
    pub text_size: f32,
    /// Shown when there is nothing to draw.
    #[serde(default)]
    pub no_rows_text: Option<String>,
}

fn other() -> String {
    "Other".into()
}

fn chart_text_size() -> f32 {
    8.0
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChartForm {
    /// Upright.
    Column,
    /// Lying down, which leaves room for long names.
    Bar,
    Line,
    Pie,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChartValue {
    /// Expression, usually an aggregate, without the leading `=`.
    pub value: String,
    /// Names the series when there are several.
    #[serde(default)]
    pub label: String,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Legend {
    None,
    #[default]
    Bottom,
    Right,
}

/// A data region covering tables and matrices. `rows` and `columns` form a body grid.
/// The leaves of `row_groups` map to body rows in order, and the leaves of
/// `column_groups` map to body columns in order. A plain table has only static column
/// members.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tablix {
    pub dataset: String,
    #[serde(default)]
    pub filter: Option<String>,
    /// Only the largest or smallest of the rows that `filter` leaves.
    #[serde(default)]
    pub top: Option<Top>,
    pub columns: Vec<Um>,
    pub rows: Vec<TablixRow>,
    pub row_groups: Vec<Member>,
    /// Empty means one static member per column.
    #[serde(default)]
    pub column_groups: Vec<Member>,
    /// Widths of the columns holding row-group headers, outermost first.
    #[serde(default)]
    pub row_header_widths: Vec<Um>,
    /// Heights of the rows holding column-group headers, outermost first.
    #[serde(default)]
    pub column_header_heights: Vec<Um>,
    /// Fills the space above the row headers and left of the column headers.
    #[serde(default)]
    pub corner: Cell,
    /// Shown in place of the region when the dataset has no rows.
    #[serde(default)]
    pub no_rows_text: Option<String>,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TablixRow {
    /// Minimum height. The row grows with its content.
    pub height: Um,
    pub cells: Vec<Cell>,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Cell {
    /// The cells covered by a span are still present in the row and are ignored.
    pub col_span: usize,
    /// Fills the cell. Lines, charts and nested tablixes are not allowed. A rectangle in a
    /// cell can hold a line or a chart.
    pub content: Option<ItemKind>,
}

impl Default for Cell {
    fn default() -> Self {
        Cell { col_span: 1, content: None }
    }
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Member {
    /// `None` is a static row or column that appears once per parent instance.
    pub group: Option<Group>,
    pub header: Option<Cell>,
    pub children: Vec<Member>,
    pub visible: Option<Prop<bool>>,
    /// Only for rows without a group in them: print again at the top of each page the parent continues on.
    pub repeat: bool,
    /// Row groups only: start on a new page rather than split, if the group fits on one.
    pub keep_together: bool,
    /// Row groups only.
    pub page_break: PageBreak,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    /// Usable as the scope of an aggregate.
    pub name: String,
    /// Grouping expressions, without the leading `=`. Empty means one instance per row.
    #[serde(default)]
    pub by: Vec<String>,
    /// Empty keeps the order of first appearance.
    #[serde(default)]
    pub sort: Vec<Sort>,
    /// Leaves out the groups for which it is not true. Totals around them still count their rows.
    #[serde(default)]
    pub filter: Option<String>,
    /// Only the largest or smallest of the groups that `filter` leaves.
    #[serde(default)]
    pub top: Option<Top>,
}

/// The largest or smallest few. More than `count` are kept when the last ones are equal.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Top {
    /// Expression to compare by, without the leading `=`.
    pub by: String,
    pub count: Prop<f64>,
    /// `count` is a share of all, out of 100.
    #[serde(default)]
    pub percent: bool,
    #[serde(default)]
    pub smallest: bool,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sort {
    pub by: String,
    #[serde(default)]
    pub descending: bool,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageBreak {
    #[default]
    None,
    Before,
    Between,
    After,
}
