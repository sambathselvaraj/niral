//! Tables and matrices. First the groups are expanded into instances and every row is
//! evaluated and measured, then the rows are dealt out over pages.

use super::fragment::{Cursor, Fragment, Head, Pager, cut, shifted, strips};
use super::{Boxed, LayoutError, MAX_PAGES, Renderer, Result};
use crate::compile::{CCell, CGroup, CMember, CRow, CTablix, CTop};
use crate::display::Rect;
use crate::expr::{Context, Expr, RowScope};
use crate::model::PageBreak;
use crate::text::{HAlign, SANS, TextStyle};
use crate::units::Um;
use crate::value::{DataTable, Value};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

pub(super) type Rows = Arc<[u32]>;

/// A member expanded over the data: a static member once, a group once per distinct key.
pub(super) struct Instance<'t> {
    pub(super) member: &'t CMember,
    /// The first instance of its member under this parent.
    pub(super) first: bool,
    pub(super) scope: Option<Arc<RowScope>>,
    pub(super) children: Vec<Instance<'t>>,
}

/// One output column of the body.
pub(super) struct Column {
    pub(super) body: usize,
    pub(super) width: Um,
    /// Column groups around it, outermost first. Empty for an ordinary column.
    pub(super) scopes: Vec<Arc<RowScope>>,
    /// Which rows belong to it, for a column inside a group.
    pub(super) members: Option<Arc<Vec<bool>>>,
}

/// Column groups expanded over the data.
pub(super) struct Expanded<'t> {
    /// How many scopes surround the region. Any beyond that belong to column groups.
    pub(super) around: usize,
    pub(super) columns: Vec<Column>,
    pub(super) headers: Vec<ColumnHeader<'t>>,
}

impl Expanded<'_> {
    pub(super) fn around(around: usize) -> Self {
        Expanded { around, columns: Vec::new(), headers: Vec::new() }
    }
}

pub(super) struct ColumnHeader<'t> {
    pub(super) cell: &'t CCell,
    pub(super) levels: Range<usize>,
    pub(super) columns: Range<usize>,
    pub(super) context: Context,
}

struct RowCell {
    column: usize,
    width: Um,
    boxed: Boxed,
}

struct RowData {
    height: Um,
    cells: Vec<RowCell>,
}

enum Node {
    Row { index: usize, repeat: bool, leads: bool },
    Group(Box<GroupNode>),
}

impl Node {
    fn repeats(&self) -> bool {
        match self {
            Node::Row { repeat, .. } => *repeat,
            Node::Group(group) => group.repeat,
        }
    }
}

struct GroupNode {
    header: Option<GroupHeader>,
    children: Vec<Node>,
    height: Um,
    keep_together: bool,
    /// Ordinary rows with a header of their own, to print again on each page.
    repeat: bool,
    leads: bool,
    break_before: bool,
    break_after: bool,
}

struct GroupHeader {
    x: Um,
    width: Um,
    boxed: Boxed,
}

/// A run of body columns that share a sheet.
struct Segment {
    columns: Range<usize>,
    band: Fragment,
}

/// The rows that a table or chart starts from, and the name of its dataset if that is all of them.
/// Inside a table of the same dataset, only the rows around it count, and the name goes on to mean
/// those of the outermost table.
pub(super) fn region<'d>(
    dataset: &'d str,
    context: &Context,
) -> Option<(Arc<RowScope>, Option<&'d str>)> {
    let whole = context.data.get(dataset)?;
    let around = context.scopes.iter().rev().find(|s| Arc::ptr_eq(s.table(), whole.table()));
    let around = around.unwrap_or(whole);
    Some((around.clone(), Arc::ptr_eq(around, whole).then_some(dataset)))
}

impl<'a> Renderer<'a> {
    pub(super) fn tablix(
        &mut self,
        pager: &mut Pager,
        t: &CTablix,
        name: &str,
        context: &Context,
        at: Cursor,
        x: Um,
    ) -> Result<Cursor> {
        let Some((around, own)) = region(&t.dataset, context) else { return Ok(at) };
        let table = around.table().clone();
        let rows = self.filtered(&t.filter, &t.top, name, context, &around)?;

        if let (true, Some(text)) = (rows.is_empty(), &t.no_rows_text) {
            let style = TextStyle { family: SANS.into(), size: 900, bold: false, italic: true };
            let width = t.row_header_widths.iter().chain(&t.columns).copied().sum();
            let shaped = self.shaper.shape(text, &style, HAlign::Left, width);
            let mut fragment = Fragment { height: shaped.height(), ..Fragment::default() };
            for (line, l) in shaped.lines.iter().enumerate() {
                fragment.prims.push(crate::display::Prim::Text {
                    rect: Rect::new(Um::ZERO, l.top, width, l.height),
                    text: shaped.clone(),
                    line,
                    color: Default::default(),
                });
            }
            return Ok(pager.place(fragment, x, at).1);
        }

        let filtered = RowScope::new(own, table.clone(), rows.clone(), false);
        let outer = context.within(filtered);
        let (column_tree, _) = self.instances(&t.column_members, &rows, &outer)?;
        let (row_tree, ordered) = self.instances(&t.row_members, &rows, &outer)?;
        let context = context.within(RowScope::new(own, table, ordered, false));

        let mut expanded = Expanded::around(context.scopes.len());
        self.expand_columns(t, &column_tree, &context, 0, &mut expanded)?;
        let Expanded { columns, headers, .. } = expanded;

        let header_width: Um = t.row_header_widths.iter().copied().sum();
        // Only a page can go on to the right.
        let room = if pager.endless { pager.height } else { pager.width - x - header_width };
        let ranges = segments(t, &columns, room);
        for range in &ranges {
            let width: Um = columns[range.clone()].iter().map(|c| c.width).sum();
            if x + header_width + width > pager.width + Um(100) {
                self.warn(
                    name,
                    match pager.endless {
                        true => "it is wider than its place",
                        false => "a column is wider than the page",
                    },
                );
            }
        }
        let segments = self.header_bands(t, &context, &columns, &headers, ranges, header_width)?;

        let mut data = Vec::new();
        let nodes = self.row_nodes(t, &row_tree, &context, 0, &columns, &mut data)?;
        drop(row_tree);

        let mut placer = Placer {
            renderer: self,
            pager,
            name,
            columns: &columns,
            segments: &segments,
            data,
            x,
            header_width,
            at,
            fresh: at.y == Um::ZERO,
            open: vec![Open::default()],
            break_pending: false,
        };
        placer.start(&nodes)?;
        placer.nodes(&nodes)?;
        placer.end_heads(0);
        Ok(placer.at)
    }

    pub(super) fn filtered(
        &mut self,
        filter: &Option<Expr>,
        top: &Option<CTop>,
        name: &str,
        context: &Context,
        whole: &Arc<RowScope>,
    ) -> Result<Rows> {
        if self.outline || filter.is_none() && top.is_none() {
            return Ok(whole.rows().clone());
        }
        let mut inner = context.within(whole.clone());
        let mut kept = Vec::new();
        for &row in whole.rows().iter() {
            inner.row = Some(row);
            if self.passes(filter, &inner, name)? {
                kept.push(row);
            }
        }
        if let Some(top) = top {
            let mut keys = Vec::with_capacity(kept.len());
            for &row in &kept {
                inner.row = Some(row);
                keys.push(self.value(&top.by, &inner, name)?.unwrap_or(Value::Null));
            }
            let mut best = self.best(top, &keys, context, name)?.into_iter();
            kept.retain(|_| best.next().unwrap_or(false));
        }
        Ok(kept.into())
    }

    fn passes(&mut self, filter: &Option<Expr>, context: &Context, name: &str) -> Result<bool> {
        let Some(filter) = filter else { return Ok(true) };
        Ok(match self.value(filter, context, name)? {
            Some(Value::Bool(yes)) => yes,
            Some(Value::Null) | None => false,
            Some(_) => {
                self.warn(name, "the filter must give true or false");
                false
            }
        })
    }

    /// Which of `keys` are among the largest or smallest. Equal ones stay together.
    fn best(
        &mut self,
        top: &CTop,
        keys: &[Value],
        context: &Context,
        name: &str,
    ) -> Result<Vec<bool>> {
        let count = self.prop(&top.count, context, name, Decimal::ZERO)?;
        let all = Decimal::from(keys.len());
        let count = match top.percent {
            false => count,
            // Like SSRS, so that the top 25% and the bottom 75% are everything together.
            true => {
                let share = count.min(Decimal::ONE_HUNDRED) * all / Decimal::ONE_HUNDRED;
                if top.smallest { share } else { share.ceil() }
            }
        };
        let count = count.clamp(Decimal::ZERO, all).trunc().to_usize().unwrap_or(0);
        let order = |a: &Value, b: &Value| {
            let order = a.sort_cmp(b);
            if top.smallest { order } else { order.reverse() }
        };
        let mut sorted: Vec<&Value> = keys.iter().collect();
        sorted.sort_by(|a, b| order(a, b));
        let last = count.checked_sub(1).and_then(|i| sorted.get(i));
        Ok(keys.iter().map(|k| last.is_some_and(|last| order(k, last).is_le())).collect())
    }

    /// The parts that the filter of a group leaves, and the rows of the others.
    pub(super) fn chosen(
        &mut self,
        group: &CGroup,
        name: &str,
        mut parts: Vec<Rows>,
        context: &Context,
        table: &Arc<DataTable>,
    ) -> Result<(Vec<Rows>, Vec<u32>)> {
        if self.outline || group.filter.is_none() && group.top.is_none() {
            return Ok((parts, Vec::new()));
        }
        let detail = group.by.is_empty();
        let within = |part: &Rows| {
            context.within(RowScope::new(Some(&group.name), table.clone(), part.clone(), detail))
        };
        let mut dropped = Vec::new();
        let mut keep = |parts: Vec<Rows>, yes: Vec<bool>| {
            let (kept, others): (Vec<_>, Vec<_>) =
                parts.into_iter().zip(yes).partition(|(_, yes)| *yes);
            dropped.extend(others.iter().flat_map(|(part, _)| part.iter().copied()));
            kept.into_iter().map(|(part, _)| part).collect::<Vec<_>>()
        };
        if group.filter.is_some() {
            let mut yes = Vec::with_capacity(parts.len());
            for part in &parts {
                yes.push(self.passes(&group.filter, &within(part), name)?);
            }
            parts = keep(parts, yes);
        }
        if let Some(top) = &group.top {
            let mut keys = Vec::with_capacity(parts.len());
            for part in &parts {
                keys.push(self.value(&top.by, &within(part), name)?.unwrap_or(Value::Null));
            }
            let yes = self.best(top, &keys, context, name)?;
            parts = keep(parts, yes);
        }
        Ok((parts, dropped))
    }

    /// Expands members over `rows`. Also returns the rows in the order they will be shown.
    pub(super) fn instances<'t>(
        &mut self,
        members: &'t [CMember],
        rows: &Rows,
        context: &Context,
    ) -> Result<(Vec<Instance<'t>>, Rows)> {
        let mut out = Vec::new();
        let mut shown: Option<Rows> = None;
        for member in members {
            let Some(group) = &member.group else {
                let (children, ordered) = self.instances(&member.children, rows, context)?;
                if member.children.iter().any(|c| c.group.is_some()) {
                    shown.get_or_insert(ordered);
                }
                out.push(Instance { member, first: true, scope: None, children });
                continue;
            };
            let detail = group.by.is_empty();
            let table = context.scopes.last().map(|s| s.table().clone()).unwrap_or_default();
            let parts = self.partition(group, &member.name, rows, context, &table)?;
            let (parts, dropped) = self.chosen(group, &member.name, parts, context, &table)?;
            let mut order: Vec<u32> = Vec::with_capacity(rows.len());
            for (i, part) in parts.into_iter().enumerate() {
                self.control.check()?;
                let (children, ordered) = if member.children.is_empty() {
                    (Vec::new(), part)
                } else {
                    let scope =
                        RowScope::new(Some(&group.name), table.clone(), part.clone(), detail);
                    self.instances(&member.children, &part, &context.within(scope))?
                };
                order.extend(ordered.iter());
                let scope = RowScope::new(Some(&group.name), table.clone(), ordered, detail);
                out.push(Instance { member, first: i == 0, scope: Some(scope), children });
            }
            // Last, so that they count in totals but not in the running ones of the others.
            order.extend(dropped);
            shown.get_or_insert(order.into());
        }
        Ok((out, shown.unwrap_or_else(|| rows.clone())))
    }

    /// Splits rows into groups by key, in sorted order or order of first appearance.
    pub(super) fn partition(
        &mut self,
        group: &CGroup,
        name: &str,
        rows: &Rows,
        context: &Context,
        table: &Arc<DataTable>,
    ) -> Result<Vec<Rows>> {
        let detail = group.by.is_empty();
        let mut parts: Vec<Vec<u32>> = Vec::new();
        if detail {
            parts = rows.iter().map(|r| vec![*r]).collect();
        } else {
            let mut found: HashMap<Vec<Value>, usize> = HashMap::new();
            let mut inner = context.clone();
            for &row in rows.iter() {
                inner.row = Some(row);
                let mut key = Vec::with_capacity(group.by.len());
                for by in &group.by {
                    let value = self.value(by, &inner, name)?.unwrap_or(Value::Null);
                    key.push(value.group_key());
                }
                let next = parts.len();
                let part = *found.entry(key).or_insert(next);
                if part == next {
                    parts.push(Vec::new());
                }
                parts[part].push(row);
            }
        }
        let mut parts: Vec<Rows> = parts.into_iter().map(Rows::from).collect();
        if !group.sort.is_empty() {
            let mut keyed = Vec::with_capacity(parts.len());
            for part in parts {
                let scope = RowScope::new(Some(&group.name), table.clone(), part.clone(), detail);
                let inner = context.within(scope);
                let mut keys = Vec::with_capacity(group.sort.len());
                for (by, _) in &group.sort {
                    keys.push(self.value(by, &inner, name)?.unwrap_or(Value::Null));
                }
                keyed.push((keys, part));
            }
            keyed.sort_by(|(a, _), (b, _)| {
                let each = a.iter().zip(b).zip(&group.sort).map(|((a, b), (_, descending))| {
                    let order = a.sort_cmp(b);
                    if *descending { order.reverse() } else { order }
                });
                each.fold(Ordering::Equal, Ordering::then)
            });
            parts = keyed.into_iter().map(|(_, part)| part).collect();
        }
        Ok(parts)
    }

    pub(super) fn is_visible(&mut self, member: &CMember, context: &Context) -> Result<bool> {
        match &member.visible {
            Some(visible) => self.prop(visible, context, &member.name, true),
            None => Ok(true),
        }
    }

    pub(super) fn expand_columns<'t>(
        &mut self,
        t: &CTablix,
        instances: &[Instance<'t>],
        context: &Context,
        level: usize,
        out: &mut Expanded<'t>,
    ) -> Result<()> {
        for instance in instances {
            let member = instance.member;
            let inner = match &instance.scope {
                Some(scope) => context.within(scope.clone()),
                None => context.clone(),
            };
            if !self.is_visible(member, &inner)? {
                continue;
            }
            let start = out.columns.len();
            let mut below = level;
            if member.header.is_some() {
                below += 1;
            }
            if let Some(body) = member.leaf {
                let scopes = inner.scopes[out.around..].to_vec();
                let members = scopes.last().map(|scope| {
                    let mut members = vec![false; scope.table().rows().len()];
                    for row in scope.rows().iter() {
                        members[*row as usize] = true;
                    }
                    Arc::new(members)
                });
                out.columns.push(Column { body, width: t.columns[body], scopes, members });
            } else {
                self.expand_columns(t, &instance.children, &inner, below, out)?;
            }
            if let (Some(cell), true) = (&member.header, out.columns.len() > start) {
                let end = if member.header_levels_below == 0 {
                    t.column_header_heights.len()
                } else {
                    level + 1
                };
                out.headers.push(ColumnHeader {
                    cell,
                    levels: level..end,
                    columns: start..out.columns.len(),
                    context: inner,
                });
            }
        }
        Ok(())
    }

    /// Draws the corner and column headers for each sheet.
    fn header_bands(
        &mut self,
        t: &CTablix,
        context: &Context,
        columns: &[Column],
        headers: &[ColumnHeader],
        ranges: Vec<Range<usize>>,
        header_width: Um,
    ) -> Result<Vec<Segment>> {
        let mut heights = t.column_header_heights.clone();
        if heights.is_empty() {
            let empty = |columns| Segment { columns, band: Fragment::default() };
            return Ok(ranges.into_iter().map(empty).collect());
        }
        let offsets = offsets(columns);
        let mut drawn = Vec::new();
        for (sheet, range) in ranges.iter().enumerate() {
            for header in headers {
                // A header over columns on two sheets is drawn on each.
                let from = header.columns.start.max(range.start);
                let to = header.columns.end.min(range.end);
                let Some(content) = &header.cell.content else { continue };
                if from >= to {
                    continue;
                }
                let x = header_width + offsets[from] - offsets[range.start];
                let width = offsets[to] - offsets[from];
                let boxed = self.boxed(content, width, &header.context, &header.cell.name)?;
                drawn.push((sheet, x, width, header.levels.clone(), boxed));
            }
        }
        if let (Some(corner), true) = (&t.corner.content, header_width > Um::ZERO) {
            let boxed = self.boxed(corner, header_width, context, &t.corner.name)?;
            let needed = boxed.min_height();
            let levels = 0..heights.len();
            for sheet in 1..ranges.len() {
                let again = self.boxed(corner, header_width, context, &t.corner.name)?;
                drawn.push((sheet, Um::ZERO, header_width, levels.clone(), again));
            }
            drawn.push((0, Um::ZERO, header_width, levels, boxed));
            grow_last(&mut heights, 0..t.column_header_heights.len(), needed);
        }
        // Cells within one level first, so that taller spans only add what is still missing.
        drawn.sort_by_key(|(_, _, _, levels, _)| levels.len());
        for (_, _, _, levels, boxed) in &drawn {
            grow_last(&mut heights, levels.clone(), boxed.min_height());
        }
        let total: Um = heights.iter().copied().sum();
        let mut segments: Vec<Segment> = ranges
            .into_iter()
            .map(|columns| Segment {
                columns,
                band: Fragment { height: total, ..Fragment::default() },
            })
            .collect();
        for (sheet, x, width, levels, boxed) in drawn {
            let y = heights[..levels.start].iter().copied().sum();
            let height = heights[levels].iter().copied().sum();
            segments[sheet].band.add(boxed.draw(width, height), x, y);
        }
        Ok(segments)
    }

    /// Evaluates every row under `instances` and describes how they are grouped.
    fn row_nodes(
        &mut self,
        t: &CTablix,
        instances: &[Instance],
        context: &Context,
        level: usize,
        columns: &[Column],
        data: &mut Vec<RowData>,
    ) -> Result<Vec<Node>> {
        let mut nodes = Vec::with_capacity(instances.len());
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
            let start = data.len();
            let below = level + usize::from(member.header.is_some());
            let children = if let Some(body) = member.leaf {
                let row = self.row(t, body, &inner, columns)?;
                data.push(row);
                vec![Node::Row { index: start, repeat: member.repeat, leads: member.leads }]
            } else {
                self.row_nodes(t, &instance.children, &inner, below, columns, data)?
            };
            if instance.scope.is_none() && member.header.is_none() && member.leaf.is_some() {
                nodes.extend(children);
                continue;
            }
            let header = match &member.header {
                Some(CCell { content: Some(content), name, .. }) if data.len() > start => {
                    let end = if member.header_levels_below == 0 {
                        t.row_header_widths.len()
                    } else {
                        level + 1
                    };
                    let x = t.row_header_widths[..level].iter().copied().sum();
                    let width = t.row_header_widths[level..end].iter().copied().sum();
                    let boxed = self.boxed(content, width, &inner, name)?;
                    // The header needs room even if its rows are short.
                    let height: Um = data[start..].iter().map(|r| r.height).sum();
                    if let (missing @ Um(1..), Some(last)) =
                        (boxed.min_height() - height, data.last_mut())
                    {
                        last.height += missing;
                    }
                    Some(GroupHeader { x, width, boxed })
                }
                _ => None,
            };
            nodes.push(Node::Group(Box::new(GroupNode {
                header,
                children,
                height: data[start..].iter().map(|r| r.height).sum(),
                keep_together: member.keep_together,
                repeat: member.repeat,
                leads: member.leads,
                break_before: match member.page_break {
                    PageBreak::Before => true,
                    PageBreak::Between => !instance.first,
                    PageBreak::None | PageBreak::After => false,
                },
                break_after: member.page_break == PageBreak::After,
            })));
        }
        Ok(nodes)
    }

    fn row(
        &mut self,
        t: &CTablix,
        body: usize,
        context: &Context,
        columns: &[Column],
    ) -> Result<RowData> {
        let row = &t.rows[body];
        let mut out = RowData { height: row.height, cells: Vec::new() };
        for (covered, cell) in row.covering(columns) {
            let Some(content) = &cell.content else { continue };
            let width = columns[covered.clone()].iter().map(|c| c.width).sum();
            let column = covered.start;
            let boxed = match &columns[column].members {
                None => self.boxed(content, width, context, &cell.name)?,
                Some(_) => {
                    self.boxed(content, width, &columns[column].context(context), &cell.name)?
                }
            };
            out.height = out.height.max(boxed.min_height());
            out.cells.push(RowCell { column, width, boxed });
        }
        Ok(out)
    }
}

impl CRow {
    /// The cells of a row with the output columns each one covers.
    pub(super) fn covering<'c>(
        &'c self,
        columns: &[Column],
    ) -> impl Iterator<Item = (Range<usize>, &'c CCell)> {
        let mut next = 0;
        std::iter::from_fn(move || {
            let start = next;
            let cell = &self.cells[columns.get(start)?.body];
            let first = columns[start].body;
            // A span shrinks when some of the columns it covers are hidden.
            let spanned = columns[start..]
                .iter()
                .take_while(|c| (first..first + cell.span).contains(&c.body));
            next += if cell.span == 1 { 1 } else { spanned.count() };
            Some((start..next, cell))
        })
    }
}

/// Left edge of each column, plus the right edge of the last.
fn offsets(columns: &[Column]) -> Vec<Um> {
    let mut out = Vec::with_capacity(columns.len() + 1);
    let mut x = Um::ZERO;
    out.push(x);
    for column in columns {
        x += column.width;
        out.push(x);
    }
    out
}

/// Deals columns out over sheets, never breaking inside a column span.
fn segments(t: &CTablix, columns: &[Column], room: Um) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < columns.len() {
        let mut width = Um::ZERO;
        let mut end = start;
        let mut allowed = None;
        while end < columns.len() {
            if end > start && t.can_break_before[columns[end].body] {
                allowed = Some(end);
            }
            width += columns[end].width;
            if width > room + Um(100) && allowed.is_some() {
                break;
            }
            end += 1;
        }
        let stop = if end < columns.len() { allowed.unwrap_or(end) } else { end };
        out.push(start..stop);
        start = stop;
    }
    if out.is_empty() {
        out.push(0..0);
    }
    out
}

fn grow_last(heights: &mut [Um], levels: Range<usize>, needed: Um) {
    let height: Um = heights[levels.clone()].iter().copied().sum();
    if let (missing @ Um(1..), Some(last)) = (needed - height, heights[levels].last_mut()) {
        *last += missing;
    }
}

/// A group whose rows are being placed.
#[derive(Default)]
struct Open<'n> {
    header: Option<&'n GroupHeader>,
    /// Where its header starts on the current page.
    top: Um,
    /// What to print again on each new page.
    repeated: Vec<&'n Node>,
}

struct Placer<'p, 'n, 'r, 'a> {
    renderer: &'r mut Renderer<'a>,
    pager: &'p mut Pager,
    name: &'n str,
    columns: &'n [Column],
    segments: &'n [Segment],
    data: Vec<RowData>,
    x: Um,
    header_width: Um,
    at: Cursor,
    /// Nothing but repeated headers on this page yet, so moving on would gain nothing.
    fresh: bool,
    open: Vec<Open<'n>>,
    break_pending: bool,
}

impl<'n> Placer<'_, 'n, '_, '_> {
    fn band_height(&self) -> Um {
        self.segments[0].band.height
    }

    fn room(&self) -> Um {
        self.pager.height - self.at.y
    }

    /// Room for rows on a new page, after the repeated headers.
    fn capacity(&self) -> Um {
        let repeated = self.open.iter().flat_map(|o| &o.repeated);
        self.pager.height - self.band_height() - repeated.map(|n| self.node_height(n)).sum()
    }

    fn node_height(&self, node: &Node) -> Um {
        match node {
            Node::Row { index, .. } => self.data[*index].height,
            Node::Group(group) => group.children.iter().map(|n| self.node_height(n)).sum(),
        }
    }

    fn start(&mut self, nodes: &'n [Node]) -> Result<()> {
        let needed = self.band_height() + self.lead(nodes);
        if !self.fresh && needed > self.room() {
            self.at = Cursor { page: self.at.page + 1, y: Um::ZERO };
            self.fresh = true;
        }
        self.keep(needed);
        let top = self.at.y;
        self.band();
        self.head(top, 0);
        Ok(())
    }

    /// Asks the page around an endless one not to end in the next `height`.
    fn keep(&mut self, height: Um) {
        if self.pager.endless && height > Um::ZERO {
            self.pager.keeps.push((self.at.y, self.at.y + height));
        }
    }

    /// Everything drawn since `top`, from drawing number `first` on, is a heading for what follows.
    fn head(&mut self, top: Um, first: usize) {
        let height = self.at.y - top;
        if !self.pager.endless || height <= Um::ZERO {
            return;
        }
        let drawn = self.pager.sheet(0, 0)[first..].to_vec();
        let prims = shifted(drawn, Um::ZERO, Um::ZERO - top).collect();
        let (from, to) = (self.at.y, Um(i64::MAX / 8));
        self.pager.heads.push(Head { from, to, x: Um::ZERO, height, prims });
    }

    /// The headings from number `first` on end here.
    fn end_heads(&mut self, first: usize) {
        for head in self.pager.heads.iter_mut().skip(first) {
            head.to = head.to.min(self.at.y);
        }
    }

    fn band(&mut self) {
        for (sheet, segment) in self.segments.iter().enumerate() {
            let prims = segment.band.prims.clone();
            self.pager.sheet(self.at.page, sheet).extend(shifted(prims, self.x, self.at.y));
        }
        self.at.y += self.band_height();
    }

    /// Height that must fit together for the first of `nodes` to start here.
    fn lead(&self, nodes: &[Node]) -> Um {
        let mut height = Um::ZERO;
        for node in nodes {
            match node {
                Node::Row { index, leads: true, .. } => height += self.data[*index].height,
                Node::Row { index, .. } => {
                    height += self.start_height(*index);
                    break;
                }
                Node::Group(g) if g.leads => height += self.node_height(node),
                Node::Group(g) => {
                    height += self.lead(&g.children);
                    break;
                }
            }
        }
        height
    }

    /// How much of a row has to fit where it starts: all of it, unless it is longer than a page
    /// and a table in it says where it can be divided.
    fn start_height(&self, index: usize) -> Um {
        let row = &self.data[index];
        if !self.pager.endless && row.height <= self.capacity() {
            return row.height;
        }
        row.cells.iter().filter_map(|c| c.boxed.first_keep()).max().unwrap_or(row.height)
    }

    fn nodes(&mut self, nodes: &'n [Node]) -> Result<()> {
        let heads = self.pager.heads.len();
        for (i, node) in nodes.iter().enumerate() {
            let (top, first) = match self.pager.endless && node.repeats() {
                true => (self.at.y, self.pager.sheet(0, 0).len()),
                false => (Um::ZERO, 0),
            };
            match node {
                Node::Row { index, repeat, leads } => {
                    let needed =
                        if *leads { self.lead(&nodes[i..]) } else { self.start_height(*index) };
                    self.row(*index, needed)?;
                    if !repeat {
                        // Not needed again, and long tables have many of these.
                        self.data[*index].cells = Vec::new();
                    }
                }
                Node::Group(group) => {
                    let ahead = if group.leads { self.lead(&nodes[i..]) } else { Um::ZERO };
                    self.group(group, ahead)?;
                }
            }
            if node.repeats()
                && let Some(open) = self.open.last_mut()
            {
                open.repeated.push(node);
                self.head(top, first);
            }
        }
        self.end_heads(heads);
        Ok(())
    }

    /// `ahead` is the height to keep on one page, if what follows belongs to it.
    fn group(&mut self, group: &'n GroupNode, ahead: Um) -> Result<()> {
        if self.pager.endless && (group.break_before || group.break_after) {
            self.renderer.warn(self.name, "only a table directly on the page can start new pages");
        } else if (group.break_before || self.break_pending) && !self.fresh {
            self.new_page()?;
        }
        let whole = group.keep_together && group.height <= self.capacity();
        if whole {
            self.keep(group.height);
        }
        let needed = if whole { group.height } else { self.lead(&group.children) };
        let needed = if ahead <= self.capacity() { needed.max(ahead) } else { needed };
        if !self.fresh && needed > self.room() {
            self.new_page()?;
        }
        self.open.push(Open {
            header: group.header.as_ref(),
            top: self.at.y,
            repeated: Vec::new(),
        });
        self.nodes(&group.children)?;
        if let Some(Open { header: Some(header), top, .. }) = self.open.pop() {
            self.group_header(header, top);
        }
        self.break_pending |= group.break_after && !self.pager.endless;
        Ok(())
    }

    /// Draws a row-group header beside its rows on this page.
    fn group_header(&mut self, header: &GroupHeader, top: Um) {
        let height = self.at.y - top;
        if height <= Um::ZERO {
            return;
        }
        for sheet in 0..self.segments.len() {
            let drawn = header.boxed.draw(header.width, height).clip(height);
            let x = self.x + header.x;
            self.pager.sheet(self.at.page, sheet).extend(shifted(drawn.prims, x, top));
        }
    }

    fn new_page(&mut self) -> Result<()> {
        self.renderer.control.check()?;
        for (header, top) in
            self.open.iter().filter_map(|o| Some((o.header?, o.top))).collect::<Vec<_>>()
        {
            self.group_header(header, top);
        }
        self.at = Cursor { page: self.at.page + 1, y: Um::ZERO };
        if self.at.page >= MAX_PAGES {
            return Err(LayoutError::TooLong);
        }
        self.break_pending = false;
        self.band();
        // Headers that leave almost no room for rows would never let the table finish.
        let repeat = self.capacity() >= Um(self.pager.height.0 / 4);
        if !repeat {
            self.renderer.warn(self.name, "the repeated rows are too tall to repeat");
        }
        for i in 0..self.open.len() {
            self.open[i].top = self.at.y;
            if repeat {
                for node in self.open[i].repeated.clone() {
                    self.draw_again(node);
                }
            }
        }
        self.fresh = true;
        Ok(())
    }

    fn draw_again(&mut self, node: &Node) {
        match node {
            Node::Row { index, .. } => self.draw_row(*index),
            Node::Group(group) => {
                let top = self.at.y;
                group.children.iter().for_each(|n| self.draw_again(n));
                if let Some(header) = &group.header {
                    self.group_header(header, top);
                }
            }
        }
    }

    fn draw_row(&mut self, index: usize) {
        for sheet in 0..self.segments.len() {
            let fragment = self.row_fragment(index, sheet);
            self.pager.put(fragment, sheet, self.x, self.at);
        }
        self.at.y += self.data[index].height;
    }

    fn row_fragment(&self, index: usize, sheet: usize) -> Fragment {
        let row = &self.data[index];
        let range = &self.segments[sheet].columns;
        let mut out = Fragment { height: row.height, ..Fragment::default() };
        let mut x = self.header_width;
        let mut next = range.start;
        for cell in row.cells.iter().filter(|c| range.contains(&c.column)) {
            x += self.columns[next..cell.column].iter().map(|c| c.width).sum();
            next = cell.column;
            out.add(cell.boxed.draw(cell.width, row.height), x, Um::ZERO);
        }
        out
    }

    /// Places a row, on a new page unless `needed` still fits on this one.
    fn row(&mut self, index: usize, needed: Um) -> Result<()> {
        let height = self.data[index].height;
        // Keeping a heading with what follows is not worth it if a whole page is too short.
        let needed = if needed > self.capacity() { self.start_height(index) } else { needed };
        if (needed > self.room() || self.break_pending) && !self.fresh {
            self.new_page()?;
        }
        self.break_pending = false;
        if height <= self.room() {
            self.keep(needed);
            self.keep(height);
            self.draw_row(index);
            self.fresh = false;
            return Ok(());
        }

        // Taller than a page: split it where no line of text is cut.
        let parts: Vec<Fragment> =
            (0..self.segments.len()).map(|sheet| self.row_fragment(index, sheet)).collect();
        let mut from = Um::ZERO;
        loop {
            let limit = from + self.room();
            let to = match height <= limit {
                true => height,
                false => cut(&parts, from, limit, self.pager.height, self.fresh),
            };
            if to > from {
                for (sheet, part) in parts.iter().enumerate() {
                    let part = part.slice(from, to);
                    let prims = shifted(part.prims, self.x, self.at.y);
                    self.pager.sheet(self.at.page, sheet).extend(prims);
                }
                self.at.y += to - from;
                self.fresh = false;
                from = to;
            }
            if from >= height {
                return Ok(());
            }
            self.new_page()?;
            if let Some((height, strips)) = strips(&parts, from, self.room()) {
                for (sheet, strip) in strips.into_iter().enumerate() {
                    let prims = shifted(strip.prims, self.x, self.at.y);
                    self.pager.sheet(self.at.page, sheet).extend(prims);
                }
                self.at.y += height;
            }
        }
    }
}
