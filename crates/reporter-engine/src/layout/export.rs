//! Evaluates the tables of a report into grids of values, for spreadsheets. Uses the same
//! groups, filters and visibility as the pages, so an export never holds more than they show.

use super::tablix::{Column, Expanded, Instance, Rows};
use super::{LayoutError, Renderer, Result, Warning, top_down};
use crate::compile::{CItem, CKind, CReport, CTablix};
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

/// The rows of a sheet while they are being filled in.
struct Grid<'c> {
    t: &'c CTablix,
    columns: &'c [Column],
    /// How many columns hold the headings of the rows.
    levels: usize,
    sheet: &'c mut Sheet,
    /// Still among the headings that start the table.
    heading: bool,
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
                CKind::Tablix(_) | CKind::Rectangle(_)
                    if !self.prop(&item.visible, context, &item.name, true)? => {}
                CKind::Tablix(t) => out.extend(self.sheet(t, &item.name, context)?),
                CKind::Rectangle(r) => self.sheets(&r.items, context, out)?,
                _ => {}
            }
        }
        Ok(())
    }

    fn sheet(&mut self, t: &CTablix, name: &Arc<str>, context: &Context) -> Result<Option<Sheet>> {
        let Some(whole) = context.data.get(&t.dataset).cloned() else { return Ok(None) };
        let table = whole.table().clone();
        let rows = self.filtered(&t.filter, &t.top, name, context, &whole)?;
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
            return Ok(Some(sheet));
        }

        let filtered = RowScope::new(Some(&t.dataset), table.clone(), rows.clone(), false);
        let outer = context.within(filtered);
        let (column_tree, _) = self.instances(&t.column_members, &rows, &outer)?;
        let (row_tree, ordered) = self.instances(&t.row_members, &rows, &outer)?;
        let context = context.within(RowScope::new(Some(&t.dataset), table, ordered, false));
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

        let mut grid = Grid { t, columns: &columns, levels, sheet: &mut sheet, heading: true };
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
            CKind::Image { .. } | CKind::Line { .. } | CKind::Chart(_) | CKind::Tablix(_) => None,
        })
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
