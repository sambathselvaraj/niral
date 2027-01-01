//! Evaluates the tables of a report into grids of values, for spreadsheets. Uses the same
//! groups, filters and visibility as the pages, so an export never holds more than they show.

use super::tablix::{Column, Expanded, Instance, Rows, region};
use super::{LayoutError, Renderer, Result, Warning, top_down};
use crate::compile::{CGroup, CItem, CKind, CReport, CTablix};
use crate::display::Color;
use crate::expr::{Context, RowScope};
use crate::model::Align;
use crate::units::Um;
use crate::value::Value;
use std::ops::Range;
use std::sync::Arc;

/// What an export may hold in memory. A matrix can multiply a few thousand rows into far more.
pub(crate) const MAX_CELLS: usize = 2_000_000;

pub(crate) struct Sheet {
    pub name: Arc<str>,
    pub widths: Vec<Um>,
    /// Rows at the top that name the columns.
    pub head: usize,
    pub rows: Vec<Vec<Option<Cell>>>,
    /// Headings above the rows that cover more than one cell.
    pub spans: Vec<(Range<usize>, Range<usize>)>,
}

#[derive(Clone)]
pub(crate) struct Cell {
    pub value: Value,
    /// The value as the pages show it.
    pub text: Arc<str>,
    pub format: Arc<str>,
    pub look: Look,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(crate) struct Look {
    pub bold: bool,
    pub italic: bool,
    pub color: Color,
    pub background: Option<Color>,
    pub align: Option<Align>,
    /// Runs on over the empty cells beside it instead of breaking into lines.
    pub wide: bool,
}

impl Cell {
    fn text(text: impl Into<Arc<str>>) -> Self {
        let text = text.into();
        let (format, look) = (Arc::default(), Look::default());
        Cell { value: Value::Text(text.clone()), text, format, look }
    }
}

/// What a row of a table inside another table belongs to, such as the number of an order.
#[derive(Clone)]
pub(super) struct Lead {
    label: Arc<str>,
    width: Um,
    cell: Option<Cell>,
}

/// The rows of a sheet while they are being filled in.
struct Grid<'c> {
    t: &'c CTablix,
    columns: &'c [Column],
    /// How many columns hold the headings of the rows.
    levels: usize,
    sheet: &'c mut Sheet,
    /// Still among the headings that start the table.
    heading: bool,
    /// Whether any of its cells holds a table.
    nests: bool,
}

impl Renderer<'_> {
    pub fn export(
        mut self,
        compiled: &CReport,
        context: &Context,
    ) -> Result<(Vec<Sheet>, Vec<Warning>)> {
        let mut sheets = Vec::new();
        self.sheets(&compiled.body, context, &mut sheets)?;
        Ok((sheets, self.warnings))
    }

    fn sheets(&mut self, items: &[CItem], context: &Context, out: &mut Vec<Sheet>) -> Result<()> {
        for i in top_down(items) {
            let item = &items[i];
            match &item.kind {
                CKind::Tablix(_) | CKind::Rectangle(_) | CKind::Subreport(_)
                    if !self.prop(&item.visible, context, &item.name, true)? => {}
                CKind::Tablix(t) => {
                    out.extend(self.sheet(t, &item.name, context, false)?);
                    out.append(&mut self.inner);
                }
                CKind::Rectangle(r) => self.sheets(&r.items, context, out)?,
                CKind::Subreport(s) => {
                    self.with_report(s, &item.name, context, |inner, compiled, context| {
                        inner.sheets(&compiled.body, context, out)
                    })?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The sheet of a table. An `inner` one without rows has none.
    fn sheet(
        &mut self,
        t: &CTablix,
        name: &Arc<str>,
        context: &Context,
        inner: bool,
    ) -> Result<Option<Sheet>> {
        let Some((around, own)) = region(&t.dataset, context) else { return Ok(None) };
        let table = around.table().clone();
        let rows = self.filtered(&t.filter, &t.top, name, context, &around)?;
        let levels = t.row_header_widths.len();
        let mut sheet = Sheet {
            name: name.clone(),
            widths: t.row_header_widths.clone(),
            head: 0,
            rows: Vec::new(),
            spans: Vec::new(),
        };
        if let (true, Some(text)) = (rows.is_empty(), &t.no_rows_text) {
            sheet.widths.extend(&t.columns);
            sheet.rows.push(vec![Some(Cell::text(text.clone()))]);
            return Ok((!inner).then_some(sheet));
        }

        let filtered = RowScope::new(own, table.clone(), rows.clone(), false);
        let outer = context.within(filtered);
        let (column_tree, _) = self.instances(&t.column_members, &rows, &outer)?;
        let (row_tree, ordered) = self.instances(&t.row_members, &rows, &outer)?;
        let context = context.within(RowScope::new(own, table, ordered, false));
        let mut expanded = Expanded::around(context.scopes.len());
        self.expand_columns(t, &column_tree, &context, 0, &mut expanded)?;
        let Expanded { columns, headers, .. } = expanded;
        sheet.widths.extend(columns.iter().map(|c| c.width));

        let head = t.column_header_heights.len();
        sheet.head = head;
        sheet.rows.resize_with(head, || vec![None; levels + columns.len()]);
        if let (Some(corner), 1.., 1..) = (&t.corner.content, head, levels) {
            sheet.rows[0][0] = self.cell(corner, &context, &t.corner.name)?;
            sheet.spans.push((0..head, 0..levels));
        }
        for header in &headers {
            let Some(content) = &header.cell.content else { continue };
            let cell = self.cell(content, &header.context, &header.cell.name)?;
            let covered = header.columns.start + levels..header.columns.end + levels;
            sheet.rows[header.levels.start][covered.start] = cell;
            sheet.spans.push((header.levels.clone(), covered));
        }

        let mut contents = t.rows.iter().flat_map(|r| &r.cells).filter_map(|c| c.content.as_ref());
        let nests = contents.any(holds_rows);
        let mut grid =
            Grid { t, columns: &columns, levels, sheet: &mut sheet, heading: true, nests };
        self.grid(&mut grid, &row_tree, &context, 0)?;
        // A span of a single cell is no span.
        sheet.spans.retain(|(rows, columns)| rows.len() * columns.len() > 1);
        Ok(Some(sheet))
    }

    fn grid(
        &mut self,
        g: &mut Grid,
        instances: &[Instance],
        context: &Context,
        level: usize,
    ) -> Result<()> {
        for instance in instances {
            self.control.check()?;
            let member = instance.member;
            let inner = match &instance.scope {
                Some(scope) => context.within(scope.clone()),
                None => context.clone(),
            };
            if !self.is_visible(member, &inner)? {
                continue;
            }
            g.heading &= instance.scope.is_none() && (member.repeat || member.leaf.is_none());
            let leads = self.leads.len();
            if let (true, Some(group)) = (g.nests, &member.group) {
                self.lead(group, &member.name, &inner)?;
            }
            let start = g.sheet.rows.len();
            if let Some(body) = member.leaf {
                self.cells += g.levels + g.columns.len();
                if self.cells > MAX_CELLS {
                    return Err(LayoutError::TooManyCells);
                }
                let mut row = vec![None; g.levels + g.columns.len()];
                for (covered, cell) in g.t.rows[body].covering(g.columns) {
                    let column = &g.columns[covered.start];
                    let context = column.context(&inner);
                    let Some(content) = &cell.content else { continue };
                    let mut cell = self.cell(content, &context, &cell.name)?;
                    // Not merged, because Excel cannot sort rows with merged cells.
                    if let (Some(cell), 2..) = (&mut cell, covered.len()) {
                        cell.look.wide = true;
                        let blank = Cell { look: cell.look, ..Cell::text("") };
                        row[g.levels + covered.start + 1..g.levels + covered.end].fill(Some(blank));
                    }
                    row[g.levels + covered.start] = cell;
                }
                if g.nests {
                    let detail = member.group.as_ref().is_some_and(|g| g.by.is_empty());
                    self.inside(g, body, &row, detail, &inner)?;
                }
                g.sheet.rows.push(row);
                if g.heading {
                    g.sheet.head = g.sheet.rows.len();
                }
            } else {
                let below = level + usize::from(member.header.is_some());
                self.grid(g, &instance.children, &inner, below)?;
            }
            if let Some(header) = &member.header
                && let Some(content) = &header.content
                && g.sheet.rows.len() > start
            {
                // On every row rather than merged, so that the rows can be sorted and filtered.
                let cell = self.cell(content, &inner, &header.name)?;
                for row in &mut g.sheet.rows[start..] {
                    row[level].clone_from(&cell);
                }
            }
            self.leads.truncate(leads);
        }
        Ok(())
    }

    /// Notes what a group is about, for the tables in it.
    fn lead(&mut self, group: &CGroup, name: &str, context: &Context) -> Result<()> {
        for by in &group.by {
            let value = self.value(by, context, name)?.unwrap_or(Value::Null);
            let look = Look {
                align: matches!(value, Value::Date(_) | Value::DateTime(_)).then_some(Align::Left),
                ..Look::default()
            };
            let text = value.to_plain_text().into();
            let cell = Some(Cell { value, text, format: Arc::default(), look });
            self.leads.push(Lead { label: group.name.as_str().into(), width: Um(30_000), cell });
        }
        Ok(())
    }

    /// Adds the rows of the tables in a row to sheets of their own.
    fn inside(
        &mut self,
        g: &Grid,
        body: usize,
        row: &[Option<Cell>],
        detail: bool,
        context: &Context,
    ) -> Result<()> {
        let leads = self.leads.len();
        let first = row.iter().position(|c| c.as_ref().is_some_and(|c| !c.text.is_empty()));
        if let (true, Some(i)) = (detail, first) {
            let above = g.sheet.head.checked_sub(1).and_then(|r| g.sheet.rows[r][i].as_ref());
            let label = above.map(|c| c.text.clone()).unwrap_or_default();
            self.leads.push(Lead { label, width: g.sheet.widths[i], cell: row[i].clone() });
        }
        for (covered, cell) in g.t.rows[body].covering(g.columns) {
            if let Some(content) = &cell.content {
                let context = g.columns[covered.start].context(context);
                self.nested_sheets(content, &cell.name, &context)?;
            }
        }
        self.leads.truncate(leads);
        Ok(())
    }

    /// Adds a sheet to those of the tables in others, or its rows to the one for the same table.
    fn belongs(&mut self, mut sheet: Sheet, place: usize) {
        self.cells += self.leads.len() * sheet.rows.len();
        sheet.belong_to(&self.leads);
        match self.inner.iter_mut().find(|s| s.name == sheet.name) {
            Some(before) => before.append(sheet),
            None => self.inner.insert(place, sheet),
        }
    }

    fn nested_sheets(&mut self, kind: &CKind, name: &Arc<str>, context: &Context) -> Result<()> {
        match kind {
            CKind::Tablix(t) => {
                let place = self.inner.len();
                if let Some(sheet) = self.sheet(t, name, context, true)? {
                    self.belongs(sheet, place);
                }
            }
            CKind::Subreport(s) => {
                let mut found = Vec::new();
                self.with_report(s, name, context, |inner, compiled, context| {
                    inner.sheets(&compiled.body, context, &mut found)
                })?;
                for mut sheet in found {
                    sheet.name = format!("{name}, {}", sheet.name).into();
                    self.belongs(sheet, self.inner.len());
                }
            }
            CKind::Rectangle(r) => {
                for i in top_down(&r.items) {
                    let item = &r.items[i];
                    if holds_rows(&item.kind)
                        && self.prop(&item.visible, context, &item.name, true)?
                    {
                        self.nested_sheets(&item.kind, &item.name, context)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn cell(&mut self, kind: &CKind, context: &Context, name: &str) -> Result<Option<Cell>> {
        Ok(match kind {
            CKind::Text(t) => {
                let (value, text, _) = self.text_value(t, context, name)?;
                let format = match &t.parts[..] {
                    [only] => only.format.clone(),
                    _ => Arc::default(),
                };
                let s = &t.style;
                let look = Look {
                    bold: self.prop(&s.bold, context, name, false)?,
                    italic: self.prop(&s.italic, context, name, false)?,
                    color: self.prop(&s.color, context, name, Color::default())?,
                    background: self.background(&s.background, context, name)?,
                    align: Some(s.align).filter(|a| *a != Align::Auto),
                    wide: false,
                };
                let value = match value {
                    Some(value) => self.locale.shown(value, &format, &text),
                    None => Value::Text(text.clone()),
                };
                // Spreadsheets put dates on the right, unlike the pages.
                let is_date = matches!(value, Value::Date(_) | Value::DateTime(_));
                let look = Look { align: look.align.or(is_date.then_some(Align::Left)), ..look };
                Some(Cell { value, text, format, look })
            }
            CKind::Barcode { value, .. } => {
                Some(Cell::text(self.prop(value, context, name, "".into())?))
            }
            CKind::Rectangle(r) => {
                let background = self.background(&r.background, context, name)?;
                let mut found = Vec::new();
                for i in top_down(&r.items) {
                    let item = &r.items[i];
                    if self.prop(&item.visible, context, &item.name, true)? {
                        found.extend(self.cell(&item.kind, context, &item.name)?);
                    }
                }
                // One text keeps its value and format. Several can only be put together.
                let mut cell = if found.len() == 1 {
                    found.pop()
                } else {
                    let texts = found.iter().map(|c| &*c.text).filter(|t| !t.is_empty());
                    let text = texts.collect::<Vec<_>>().join("\n");
                    (!text.is_empty()).then(|| Cell::text(text))
                };
                if background.is_some() {
                    cell.get_or_insert_with(|| Cell::text("")).look.background = background;
                }
                cell
            }
            CKind::Image { .. }
            | CKind::Line { .. }
            | CKind::Chart(_)
            | CKind::Tablix(_)
            | CKind::Subreport(_) => None,
        })
    }
}

impl Sheet {
    /// Puts columns in front that say what every row belongs to.
    fn belong_to(&mut self, leads: &[Lead]) {
        self.widths.splice(0..0, leads.iter().map(|l| l.width));
        for (i, row) in self.rows.iter_mut().enumerate() {
            let heading = i + 1 == self.head;
            let above = i < self.head;
            row.splice(
                0..0,
                leads.iter().map(|l| match above {
                    true => heading.then(|| Cell::text(l.label.clone())),
                    false => l.cell.clone(),
                }),
            );
        }
        for (_, columns) in &mut self.spans {
            *columns = columns.start + leads.len()..columns.end + leads.len();
        }
    }

    /// Adds the rows of the same table from another place, under one heading if it is the same.
    fn append(&mut self, other: Sheet) {
        fn words(sheet: &Sheet) -> impl Iterator<Item = Vec<&str>> {
            sheet.rows[..sheet.head]
                .iter()
                .map(|r| r.iter().map(|c| c.as_ref().map_or("", |c| &*c.text)).collect())
        }
        let same = self.head == other.head && words(self).eq(words(&other));
        let skip = if same { other.head } else { 0 };
        if !same {
            let down = self.rows.len();
            let moved = other.spans.into_iter();
            self.spans.extend(moved.map(|(r, c)| (r.start + down..r.end + down, c)));
        }
        if other.widths.len() > self.widths.len() {
            self.widths = other.widths;
        }
        self.rows.extend(other.rows.into_iter().skip(skip));
    }
}

/// Whether it has rows of its own, which can go on over pages and have a sheet in an export.
pub(super) fn holds_rows(kind: &CKind) -> bool {
    match kind {
        CKind::Tablix(_) | CKind::Subreport(_) => true,
        CKind::Rectangle(r) => r.items.iter().any(|i| holds_rows(&i.kind)),
        _ => false,
    }
}

impl Column {
    /// Where a cell of this column is evaluated, given the context of its row.
    pub(super) fn context(&self, row: &Context) -> Context {
        let Some(members) = &self.members else { return row.clone() };
        let mut inner = row.clone();
        inner.scopes.extend(self.scopes.iter().cloned());
        let around = row.scopes.last();
        let rows: Rows = around
            .map(|s| s.rows().iter().copied().filter(|r| members[*r as usize]).collect())
            .unwrap_or_default();
        let table = around.map(|s| s.table().clone()).unwrap_or_default();
        inner.within(RowScope::new(None, table, rows, false))
    }
}
