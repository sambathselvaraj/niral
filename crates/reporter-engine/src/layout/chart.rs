//! Charts. The numbers are worked out exactly; only the drawing uses floating point, in
//! micrometres from the top left corner of the chart.

use super::tablix::Rows;
use super::{Renderer, Result};
use crate::compile::{CChart, CGroup};
use crate::display::{Color, Path, Point, Prim, Rect, Step};
use crate::expr::{Context, Expr, RowScope};
use crate::model::{ChartForm, Legend};
use crate::text::{HAlign, SANS, ShapedText, TextStyle};
use crate::units::Um;
use crate::value::{DataTable, Value};
use rust_decimal::Decimal;
use std::collections::HashMap;
use std::sync::Arc;

/// Checked for colour blindness: neighbours can be told apart, also when printed in grey. Any
/// two of the first six can, which is what a pie needs, as its slices touch in any order.
const PALETTE: [Color; 7] = [
    Color([0x31, 0x42, 0xc4]),
    Color([0xf0, 0x48, 0x0f]),
    Color([0x45, 0xb4, 0xda]),
    Color([0xa3, 0x21, 0x6f]),
    Color([0xe0, 0xa1, 0x00]),
    Color([0x8a, 0x45, 0x13]),
    Color([0x8f, 0x72, 0xe3]),
];
pub(crate) const MAX_SERIES: usize = PALETTE.len();
const MAX_SLICES: usize = MAX_SERIES - 1;
const MAX_CATEGORIES: usize = 1000;

const OTHER: Color = Color([0x8a, 0x90, 0xa3]);
const INK: Color = Color([0x1f, 0x22, 0x33]);
pub(super) const SOFT_INK: Color = Color([0x55, 0x5a, 0x70]);
const AXIS: Color = Color([0x95, 0x99, 0xab]);
pub(super) const GRID: Color = Color([0xe2, 0xe4, 0xec]);
const WHITE: Color = Color([0xff; 3]);

const MAX_BAR: f64 = 7000.0;
const GAP: f64 = 500.0;
const CORNER: f64 = 1000.0;
const LINE_WIDTH: f64 = 530.0;
const DOT: f64 = 900.0;
const SPACE: f64 = 1000.0;
/// Wide enough that no label wraps.
const UNWRAPPED: Um = Um::mm(10_000);

/// Which series or slices get a colour of their own. Worked out once from all the data, so
/// that a chart repeated for each group uses the same colours every time.
pub(super) struct Plan {
    slots: HashMap<Value, usize>,
    labels: Vec<Arc<str>>,
    /// Places in the list of colours. They follow the sorted names rather than the order
    /// drawn, so that charts of the same field agree with each other.
    colors: Vec<usize>,
}

struct Series {
    label: Arc<str>,
    color: Color,
    /// One per category. Nothing where there are no rows.
    values: Vec<Option<Decimal>>,
}

struct Data {
    categories: Vec<String>,
    /// Dates or numbers, where a missing label can be guessed from its neighbours.
    ordinal: bool,
    series: Vec<Series>,
}

#[derive(Clone, Copy)]
struct Area {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Area {
    fn width(&self) -> f64 {
        self.right - self.left
    }

    fn height(&self) -> f64 {
        self.bottom - self.top
    }
}

/// A line of the legend.
struct Entry {
    name: String,
    /// What follows the name, such as `: $1,800`.
    number: String,
    color: Color,
}

impl Entry {
    fn new(name: &str, color: Color) -> Self {
        Entry { name: name.into(), number: String::new(), color }
    }
}

/// Text used throughout one chart.
struct Labels<'n> {
    name: &'n str,
    style: TextStyle,
    line: f64,
}

struct Axis {
    ticks: Vec<Decimal>,
    step: Decimal,
    low: f64,
    high: f64,
}

impl Axis {
    /// Round numbers around `low..=high`, about `count` steps apart.
    fn new(low: Decimal, high: Decimal, whole: bool, count: i64) -> Option<Axis> {
        let (low, mut high) = (low.min(high), high.max(low));
        if low == high {
            high = high.checked_add(Decimal::ONE)?;
        }
        let rough = high.checked_sub(low)?.checked_div(Decimal::from(count))?;
        let mut unit = Decimal::ONE;
        while unit.checked_mul(Decimal::TEN)? <= rough {
            unit *= Decimal::TEN;
        }
        while unit > rough {
            unit = unit.checked_div(Decimal::TEN).filter(|u| !u.is_zero())?;
        }
        let steps = [1, 2, 5, 10].map(|n| unit.checked_mul(Decimal::from(n)));
        let mut step = steps.into_iter().flatten().find(|s| *s >= rough)?;
        if whole {
            step = step.max(Decimal::ONE);
        }
        let first = low.checked_div(step)?.floor();
        let last = high.checked_div(step)?.ceil();
        let mut ticks = Vec::new();
        let mut at = first;
        while at <= last {
            ticks.push(at.checked_mul(step)?);
            at = at.checked_add(Decimal::ONE)?;
        }
        let (low, high) = (number(*ticks.first()?), number(*ticks.last()?));
        (high > low).then_some(Axis { ticks, step: step.normalize(), low, high })
    }

    fn fraction(&self, value: f64) -> f64 {
        (value - self.low) / (self.high - self.low)
    }

    /// Where bars start: zero, which is always on the axis of a bar chart.
    fn base(&self) -> f64 {
        0f64.clamp(self.low, self.high)
    }
}

/// Something to draw while there is no data. No numbers are printed with it.
fn made_up(c: &CChart) -> Data {
    let stand_in = |group: &CGroup| group.by.first().map_or("[…]".into(), Expr::stand_in);
    let names: Vec<Arc<str>> = match (&c.form, &c.series) {
        (ChartForm::Pie, _) => vec![stand_in(&c.category).into(); 3],
        (_, Some(series)) => vec![stand_in(series).into(); 2],
        _ => c.values.iter().map(|(_, label)| label.clone()).collect(),
    };
    let categories = match c.form {
        ChartForm::Pie => Vec::new(),
        _ => vec![stand_in(&c.category); 4],
    };
    let series = names.into_iter().enumerate().map(|(slot, label)| {
        let color = c.colors.get(slot).or(PALETTE.get(slot)).copied().unwrap_or(OTHER);
        let value = |at| Some(Decimal::from([5, 3, 4, 6][(slot + at) % 4]));
        Series { label, color, values: (0..categories.len().max(1)).map(value).collect() }
    });
    Data { ordinal: false, series: series.collect(), categories }
}

impl Renderer<'_> {
    pub(super) fn chart(
        &mut self,
        c: &CChart,
        name: &str,
        context: &Context,
        width: Um,
        height: Um,
    ) -> Result<Vec<Prim>> {
        let mut out = Vec::new();
        let mut area = Area { left: 0.0, top: 0.0, right: width.0 as f64, bottom: height.0 as f64 };
        let style =
            TextStyle { family: SANS.into(), size: c.text_size, bold: false, italic: false };
        let line = f64::from(style.size) / 100.0 * 1.25 * 25_400.0 / 72.0;
        let labels = Labels { name, style, line };

        let title = match self.stand_in(&c.title) {
            Some(stand_in) => stand_in,
            None => self.prop(&c.title, context, name, "".into())?,
        };
        if !title.trim().is_empty() {
            let size = labels.style.size * 5 / 4;
            let style = TextStyle { size, bold: true, ..labels.style.clone() };
            let shaped = self.shaper.shape(&title, &style, HAlign::Left, width);
            self.check_characters(&shaped, name);
            put(&mut out, &shaped, 0.0, 0.0, INK);
            area.top = shaped.height().0 as f64 + line * 0.6;
        }

        let data = match self.outline {
            true => made_up(c),
            false => self.chart_data(c, name, context)?,
        };
        if !data.series.iter().any(|s| s.values.iter().any(Option::is_some)) {
            if let Some(text) = &c.no_rows_text {
                let shaped = self.shaper.shape(text, &labels.style, HAlign::Center, width);
                self.check_characters(&shaped, name);
                let y = area.top + (area.height() - shaped.height().0 as f64).max(0.0) / 2.0;
                put(&mut out, &shaped, 0.0, y, SOFT_INK);
            }
            return Ok(out);
        }
        let drawn = if c.form == ChartForm::Pie {
            self.pie(c, &labels, &data, area, &mut out)
        } else {
            let entries: Vec<_> = match data.series.len() {
                1 => Vec::new(),
                _ => data.series.iter().map(|s| Entry::new(&s.label, s.color)).collect(),
            };
            self.legend(c.legend, &entries, &labels, &mut area, &mut out);
            self.plot(c, &labels, &data, area, &mut out)
        };
        if let Err(message) = drawn {
            self.warn(name, message);
        }
        Ok(out)
    }

    // The numbers

    fn chart_data(&mut self, c: &CChart, name: &str, context: &Context) -> Result<Data> {
        let empty = Data { categories: Vec::new(), ordinal: false, series: Vec::new() };
        let Some(whole) = context.data.get(&c.dataset).cloned() else { return Ok(empty) };
        let table = whole.table().clone();

        // Inside a group of the same dataset, only the rows of that group count.
        let around = context
            .scopes
            .iter()
            .rev()
            .find(|s| !s.is_detail() && Arc::ptr_eq(s.table(), &table))
            .unwrap_or(&whole);
        let plan = self.plan(c, name, context, &whole, Arc::ptr_eq(around, &whole))?;
        let mut rows = self.filtered(&c.filter, &None, name, context, around)?;
        if rows.is_empty() {
            return Ok(empty);
        }
        // Inside a table, the dataset's name already means the rows of the whole table. The
        // scopes below have no name at all, so that they cannot hide one of the report's own.
        let own = Arc::ptr_eq(around, &whole).then_some(c.dataset.as_str());
        let context = context.within(RowScope::new(own, table.clone(), rows.clone(), false));
        rows = self.chosen_rows(c, name, rows, &context, &table)?;
        if rows.is_empty() {
            return Ok(empty);
        }

        let pie = c.form == ChartForm::Pie;
        let mut parts = if pie {
            vec![rows]
        } else {
            self.partition(&c.category, name, &rows, &context, &table)?
        };
        if parts.len() > MAX_CATEGORIES {
            self.warn(name, &format!("only the first {MAX_CATEGORIES} categories are drawn"));
            parts.truncate(MAX_CATEGORIES);
        }

        let mut categories = Vec::with_capacity(parts.len());
        let mut ordinal = true;
        // One column per slot, and one more for everything without a slot.
        let slots = plan.as_ref().map_or(c.values.len(), |p| p.labels.len() + 1);
        let mut values = vec![Vec::with_capacity(parts.len()); slots];
        for part in &parts {
            self.control.check()?;
            let scope =
                |rows: Rows| context.within(RowScope::new(None, table.clone(), rows, false));
            if !pie {
                let inner = scope(part.clone());
                let value = self.key(&c.category, name, &inner)?;
                ordinal &= !matches!(value, Value::Text(_) | Value::Bool(_));
                categories.push(self.category_label(c, name, &value));
            }
            if let Some(plan) = &plan {
                let group =
                    if pie { &c.category } else { c.series.as_ref().unwrap_or(&c.category) };
                let mut buckets = vec![Vec::new(); slots];
                let mut inner = context.clone();
                for &row in part.iter() {
                    inner.row = Some(row);
                    let key = self.key(group, name, &inner)?;
                    buckets[plan.slots.get(&key).copied().unwrap_or(slots - 1)].push(row);
                }
                for (slot, rows) in buckets.into_iter().enumerate() {
                    let value = match rows.is_empty() {
                        true => None,
                        false => self.number(c, 0, name, &scope(rows.into()))?,
                    };
                    values[slot].push(value);
                }
            } else {
                let inner = scope(part.clone());
                for (i, values) in values.iter_mut().enumerate() {
                    values.push(self.number(c, i, name, &inner)?);
                }
            }
        }

        let color = |slot: usize| c.colors.get(slot).or(PALETTE.get(slot)).copied();
        let series = values.into_iter().enumerate().map(|(slot, values)| match &plan {
            Some(plan) => match plan.labels.get(slot) {
                Some(l) => {
                    let color = color(plan.colors[slot]).unwrap_or(OTHER);
                    Series { label: l.clone(), color, values }
                }
                None => Series { label: c.other_label.clone(), color: OTHER, values },
            },
            None => {
                let label = c.values[slot].1.clone();
                Series { label, color: color(slot).unwrap_or(OTHER), values }
            }
        });
        let series =
            series.filter(|s| plan.is_none() || s.values.iter().any(Option::is_some)).collect();
        Ok(Data { categories, ordinal, series })
    }

    fn plan(
        &mut self,
        c: &CChart,
        name: &str,
        context: &Context,
        whole: &Arc<RowScope>,
        alone: bool,
    ) -> Result<Option<Arc<Plan>>> {
        let (group, limit) = match (&c.form, &c.series) {
            (ChartForm::Pie, _) => (&c.category, MAX_SLICES),
            (_, Some(series)) => (series, MAX_SERIES),
            _ => return Ok(None),
        };
        if let Some(plan) = self.chart_plans.get(&std::ptr::from_ref(c)) {
            return Ok(Some(plan.clone()));
        }
        let root =
            Context { data: context.data.clone(), scopes: Vec::new(), row: None, page: None };
        let mut rows = self.filtered(&c.filter, &None, name, &root, whole)?;
        let table = whole.table().clone();
        let scope = |rows: Rows| RowScope::new(None, table.clone(), rows, false);
        let all = RowScope::new(Some(&c.dataset), table.clone(), rows.clone(), false);
        let root = root.within(all);
        // In a group, each chart has its own largest categories. The plan is for all of them.
        if alone {
            rows = self.chosen_rows(c, name, rows, &root, &table)?;
        }
        let parts = self.partition(group, name, &rows, &root, &table)?;

        // Colours go to the largest, in the order the parts are shown.
        let mut kept: Vec<usize> = (0..parts.len()).collect();
        if parts.len() > limit {
            let mut sizes = Vec::with_capacity(parts.len());
            for part in &parts {
                self.control.check()?;
                let size = self.number(c, 0, name, &root.within(scope(part.clone())))?;
                sizes.push(size.unwrap_or_default().abs());
            }
            kept.sort_by(|a, b| sizes[*b].cmp(&sizes[*a]));
            kept.truncate(limit);
            kept.sort_unstable();
        }
        let mut plan = Plan { slots: HashMap::new(), labels: Vec::new(), colors: Vec::new() };
        let mut keys = Vec::with_capacity(kept.len());
        for i in kept {
            let key = self.key(group, name, &root.within(scope(parts[i].clone())))?;
            plan.labels.push(match c.form {
                ChartForm::Pie => self.category_label(c, name, &key).into(),
                _ => self.locale.format(&key, "").map_or_else(|_| "".into(), or_dash).into(),
            });
            plan.slots.insert(key.clone(), keys.len());
            keys.push(key);
        }
        let mut sorted: Vec<usize> = (0..keys.len()).collect();
        sorted.sort_by(|a, b| keys[*a].sort_cmp(&keys[*b]));
        plan.colors = vec![0; keys.len()];
        for (color, slot) in sorted.into_iter().enumerate() {
            plan.colors[slot] = color;
        }
        let plan = Arc::new(plan);
        self.chart_plans.insert(c, plan.clone());
        Ok(Some(plan))
    }

    /// The rows of the categories that are drawn.
    fn chosen_rows(
        &mut self,
        c: &CChart,
        name: &str,
        rows: Rows,
        context: &Context,
        table: &Arc<DataTable>,
    ) -> Result<Rows> {
        if c.category.filter.is_none() && c.category.top.is_none() {
            return Ok(rows);
        }
        let parts = self.partition(&c.category, name, &rows, context, table)?;
        let (parts, _) = self.chosen(&c.category, name, parts, context, table)?;
        let mut kept: Vec<u32> = parts.iter().flat_map(|part| part.iter().copied()).collect();
        // As before, because the first row of a category can matter.
        kept.sort_unstable();
        Ok(kept.into())
    }

    fn key(&mut self, group: &CGroup, name: &str, context: &Context) -> Result<Value> {
        let Some(by) = group.by.first() else { return Ok(Value::Null) };
        Ok(self.value(by, context, name)?.unwrap_or(Value::Null).group_key())
    }

    fn number(
        &mut self,
        c: &CChart,
        value: usize,
        name: &str,
        context: &Context,
    ) -> Result<Option<Decimal>> {
        let value = self.value(&c.values[value].0, context, name)?.unwrap_or(Value::Null);
        if value.as_decimal().is_none() && !value.is_null() {
            self.warn(name, &format!("a chart cannot draw a {} value", value.type_name()));
        }
        Ok(value.as_decimal())
    }

    // Text

    fn category_label(&mut self, c: &CChart, name: &str, value: &Value) -> String {
        or_dash(self.locale.format(value, &c.category_format).unwrap_or_else(|message| {
            self.warn(name, &message);
            value.to_plain_text()
        }))
    }

    /// A number as it appears next to a mark.
    fn amount(&mut self, c: &CChart, name: &str, number: Decimal) -> String {
        if self.outline {
            return String::new();
        }
        let format = if c.format.is_empty() { "#,##0.##" } else { &c.format };
        self.locale.format(&Value::Decimal(number), format).unwrap_or_else(|message| {
            self.warn(name, &message);
            number.normalize().to_string()
        })
    }

    /// Like `amount`, with only the decimals that the steps of the axis need.
    fn tick(&mut self, c: &CChart, name: &str, number: Decimal, step: Decimal) -> String {
        if self.outline {
            return String::new();
        }
        let places = step.scale();
        let format = match c.format.chars().next() {
            None => format!("N{places}"),
            Some('P') => format!("P{}", places.saturating_sub(2)),
            Some(kind @ ('N' | 'C' | 'F')) => format!("{kind}{places}"),
            Some(_) => return self.amount(c, name, number),
        };
        match self.locale.format(&Value::Decimal(number), &format) {
            Ok(text) => text,
            Err(_) => self.amount(c, name, number),
        }
    }

    /// One line, shortened if it is wider than `width`.
    fn fit(&mut self, text: &str, l: &Labels, width: f64) -> Arc<ShapedText> {
        let shaped = self.one_line(text, &l.style, width);
        self.check_characters(&shaped, l.name);
        shaped
    }

    pub(super) fn one_line(
        &mut self,
        text: &str,
        style: &TextStyle,
        width: f64,
    ) -> Arc<ShapedText> {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut shape =
            |text: &str| self.shaper.shape(&text.into(), style, HAlign::Left, UNWRAPPED);
        let shaped = shape(&text);
        if wide(&shaped) <= width {
            return shaped;
        }
        let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        let mut shorten = |chars: usize| shape(&format!("{}…", text[..ends[chars]].trim_end()));
        let (mut fits, mut too_long) = (0, ends.len());
        while too_long - fits > 1 {
            let middle = usize::midpoint(fits, too_long);
            if wide(&shorten(middle)) <= width { fits = middle } else { too_long = middle }
        }
        shorten(fits)
    }

    /// Names the colours, and takes the room for it from `area`.
    fn legend(
        &mut self,
        side: Legend,
        entries: &[Entry],
        l: &Labels,
        area: &mut Area,
        out: &mut Vec<Prim>,
    ) {
        if entries.is_empty() || side == Legend::None {
            return;
        }
        let swatch = l.line * 0.62;
        let indent = swatch + l.line * 0.35;
        let mut entry = |x: f64, y: f64, text: &Arc<ShapedText>, color: Color| {
            let top = y + (l.line - swatch) / 2.0;
            out.push(Prim::Fill { rect: rect(x, top, swatch, swatch), color });
            put(out, text, x + indent, y, INK);
        };
        // A name may be shortened, but never the number after it.
        let mut fit = |e: &Entry, width: f64| {
            let whole = self.fit(&format!("{}{}", e.name, e.number), l, f64::MAX);
            if e.number.is_empty() || wide(&whole) <= width {
                return self.fit(&format!("{}{}", e.name, e.number), l, width);
            }
            let number = wide(&self.fit(&e.number, l, f64::MAX));
            let name = self.fit(&e.name, l, width - number);
            self.fit(&format!("{}{}", name.text, e.number), l, f64::MAX)
        };
        if side == Legend::Right {
            let limit = area.width() * 0.5 - indent;
            let texts: Vec<_> = entries.iter().map(|e| fit(e, limit)).collect();
            let x = area.right - indent - widest(&texts);
            let height = l.line * 1.4 * entries.len() as f64;
            let top = area.top + ((area.height() - height) / 2.0).max(0.0);
            for (i, (text, e)) in texts.iter().zip(entries).enumerate() {
                entry(x, top + l.line * 1.4 * i as f64, text, e.color);
            }
            area.right = x - SPACE * 3.0;
        } else {
            let limit = (area.width() - indent).max(0.0);
            let mut rows: Vec<Vec<(f64, Arc<ShapedText>, Color)>> = vec![Vec::new()];
            let mut x = area.left;
            for e in entries {
                let text = fit(e, limit);
                let width = indent + wide(&text);
                if x > area.left && x + width > area.right {
                    rows.push(Vec::new());
                    x = area.left;
                }
                rows.last_mut().expect("starts with a row").push((x, text, e.color));
                x += width + l.line;
            }
            let top = area.bottom - l.line * 1.2 * rows.len() as f64;
            for (i, row) in rows.iter().enumerate() {
                for (x, text, color) in row {
                    entry(*x, top + l.line * 1.2 * i as f64, text, *color);
                }
            }
            area.bottom = top - l.line * 0.5;
        }
    }

    // Columns, bars and lines

    fn plot(
        &mut self,
        c: &CChart,
        l: &Labels,
        data: &Data,
        area: Area,
        out: &mut Vec<Prim>,
    ) -> std::result::Result<(), &'static str> {
        const SMALL: &str = "there is not enough room for the chart";
        const RANGE: &str = "the values are too large or too small to draw";
        let flat = c.form == ChartForm::Bar;
        let bars = c.form != ChartForm::Line;
        let stacked = bars && c.stacked && data.series.len() > 1;
        let count = data.categories.len();
        if area.width() < l.line * 6.0 || area.height() < l.line * 4.0 {
            return Err(SMALL);
        }

        let (low, high) = extent(data, bars, stacked).ok_or(RANGE)?;
        let whole =
            data.series.iter().flat_map(|s| s.values.iter().flatten()).all(|v| v.is_integer());
        let names = if flat { self.names_beside(l, data, area) } else { Vec::new() };

        // As many steps as there is room for.
        let room = if flat { area.width() - widest(&names) } else { area.height() };
        let mut steps = ((room / (l.line * 2.5)) as i64).clamp(1, 6);
        let (axis, ticks) = loop {
            let axis = Axis::new(low, high, whole, steps).ok_or(RANGE)?;
            let mut ticks = Vec::with_capacity(axis.ticks.len());
            for t in &axis.ticks {
                let text = self.tick(c, l.name, *t, axis.step);
                ticks.push(self.fit(&text, l, area.width() * 0.4));
            }
            let across = (widest(&ticks) + l.line) * axis.ticks.len() as f64;
            if !flat || across <= room || steps == 1 {
                break (axis, ticks);
            }
            steps -= 1;
        };

        let mut tags: Vec<Vec<Option<Arc<ShapedText>>>> = Vec::new();
        if c.show_values {
            for series in &data.series {
                let mut row = Vec::with_capacity(count);
                for value in &series.values {
                    let text = value.map(|v| self.amount(c, l.name, v));
                    row.push(text.map(|t| self.fit(&t, l, area.width())));
                }
                tags.push(row);
            }
        }
        let tag_width = tags.iter().flatten().flatten().map(|t| wide(t)).fold(0.0, f64::max);
        let outside = c.show_values && !stacked;

        // `plot` is where the marks go; the axis runs from `low` to `high` inside it.
        let mut plot = area;
        let mut below = Vec::new();
        let mut each_point = false;
        if flat {
            plot.left += widest(&names) + SPACE;
            plot.bottom -= l.line + SPACE;
            let end = ticks.last().map_or(0.0, |t| wide(t) / 2.0);
            plot.right -= end.max(if outside { tag_width + SPACE } else { 0.0 });
        } else {
            plot.left += widest(&ticks) + SPACE;
            plot.top += l.line * if outside { 1.2 } else { 0.5 };
            let slot = plot.width() / count as f64;
            each_point = bars || (data.series.len() == 1 && tag_width + SPACE <= slot);
            if !each_point && c.show_values {
                plot.right -= tag_width + SPACE + DOT;
            }
            below = self.names_below(c, l, data, plot.width() / count as f64);
            let height = below.iter().flatten().map(|t| t.height().0 as f64).fold(l.line, f64::max);
            plot.bottom -= height + SPACE;
        }
        if plot.width() < l.line * 2.0 || plot.height() < l.line * 2.0 {
            return Err(SMALL);
        }
        let negative = outside && low.is_sign_negative() && !low.is_zero();
        let (from, to) = match (flat, negative) {
            (true, false) => (plot.left, plot.right),
            (true, true) => (plot.left + tag_width + SPACE, plot.right),
            (false, false) => (plot.bottom, plot.top),
            (false, true) => (plot.bottom - l.line, plot.top),
        };
        let position = |value: f64| from + (to - from) * axis.fraction(value);
        let slot = if flat { plot.height() } else { plot.width() } / count as f64;
        let centre = |i: usize| (if flat { plot.top } else { plot.left }) + slot * (i as f64 + 0.5);

        // Lines behind the marks, and the labels of the axis.
        for (tick, text) in axis.ticks.iter().zip(&ticks) {
            let at = position(number(*tick));
            let (width, height) = (wide(text), text.height().0 as f64);
            if flat {
                out.push(fill(at - 50.0, plot.top, 100.0, plot.height(), GRID));
                let x = (at - width / 2.0).max(area.left);
                put(out, text, x, plot.bottom + SPACE * 0.6, SOFT_INK);
            } else {
                out.push(fill(plot.left, at - 50.0, plot.width(), 100.0, GRID));
                put(out, text, plot.left - SPACE - width, at - height / 2.0, SOFT_INK);
            }
        }

        // Names of the categories.
        let every = if flat { (l.line * 0.95 / slot).ceil().max(1.0) as usize } else { 1 };
        if every > 1 {
            self.warn(l.name, "there is no room for every name; make the chart taller");
        }
        for (i, text) in names.iter().enumerate().step_by(every) {
            let y = centre(i) - text.height().0 as f64 / 2.0;
            // Wrapped names are aligned by the text layout, within the full width.
            let width = if text.lines.len() > 1 { area.width() * 0.4 } else { wide(text) };
            put(out, text, plot.left - SPACE - width, y, INK);
        }
        for (i, text) in below.iter().enumerate() {
            let Some(text) = text else { continue };
            // Wrapped names are centred in their slot by the text layout.
            let x = if text.lines.len() > 1 {
                centre(i) - slot * NAME_SHARE / 2.0
            } else {
                let width = wide(text);
                let limit = (area.right - width).max(area.left);
                (centre(i) - width / 2.0).clamp(area.left, limit)
            };
            put(out, text, x, plot.bottom + SPACE * 0.6, INK);
        }

        let base = position(axis.base());
        if bars {
            let beside = if stacked { 1.0 } else { data.series.len() as f64 };
            let pitch = slot * 0.74 / beside;
            let gap = GAP.min(pitch * 0.15);
            let thick = (pitch - gap).min(MAX_BAR);
            let pitch = thick + gap;
            let mut crowded = false;
            for i in 0..count {
                let start = centre(i) - (pitch * beside - gap) / 2.0;
                let (mut above, mut under) = (Decimal::ZERO, Decimal::ZERO);
                for (s, series) in data.series.iter().enumerate() {
                    let Some(value) = series.values[i] else { continue };
                    let offset = if stacked { start } else { start + pitch * s as f64 };
                    let up = value >= Decimal::ZERO;
                    let mut last = true;
                    let (mut a, b) = if stacked {
                        let total = if up { &mut above } else { &mut under };
                        let before = *total;
                        *total += value;
                        last = !data.series[s + 1..].iter().any(|other| {
                            other.values[i]
                                .is_some_and(|v| !v.is_zero() && (v > Decimal::ZERO) == up)
                        });
                        (position(number(before)), position(number(*total)))
                    } else {
                        (base, position(number(value)))
                    };
                    let direction = (b - a).signum();
                    if stacked && a != base && (b - a).abs() > GAP * 2.0 {
                        a += direction * GAP * 0.8;
                    }
                    if (b - a).abs() >= 1.0 {
                        let round = if last { CORNER } else { 0.0 };
                        out.push(bar(flat, offset, thick, a, b, round, series.color));
                    }

                    let Some(tag) = tags.get(s).and_then(|t| t[i].as_ref()) else { continue };
                    let (width, height) = (wide(tag), tag.height().0 as f64);
                    let middle = offset + thick / 2.0;
                    let length = (b - a).abs();
                    let (along, across) = if flat { (width, height) } else { (height, width) };
                    let (at, color) = if stacked {
                        if along + SPACE > length || across > thick {
                            continue;
                        }
                        ((a + b) / 2.0, ink_on(series.color))
                    } else {
                        let free = if beside > 1.0 { pitch } else { slot };
                        if across * if flat { 0.8 } else { 1.0 } > free {
                            crowded = true;
                            continue;
                        }
                        // Zero has no direction of its own.
                        let away = if up == flat { 1.0 } else { -1.0 };
                        let space = if flat { SPACE * 0.6 } else { SPACE * 0.2 };
                        (b + away * (along / 2.0 + space), INK)
                    };
                    let (x, y) = if flat { (at, middle) } else { (middle, at) };
                    put(out, tag, x - width / 2.0, y - height / 2.0, color);
                }
            }
            if crowded {
                self.warn(l.name, "there is no room to show every value");
            }
        } else {
            let mut taken: Vec<f64> = Vec::new();
            for (s, series) in data.series.iter().enumerate() {
                let points: Vec<Option<(f64, f64)>> = series
                    .values
                    .iter()
                    .enumerate()
                    .map(|(i, v)| v.map(|v| (centre(i), position(number(v)))))
                    .collect();
                // A category without rows leaves a gap rather than dropping to zero.
                for run in points.split(Option::is_none).filter(|r| r.len() > 1) {
                    let mut steps = Vec::with_capacity(run.len());
                    for &(x, y) in run.iter().flatten() {
                        let p = point(x - plot.left, y - plot.top);
                        steps.push(if steps.is_empty() { Step::Move(p) } else { Step::Line(p) });
                    }
                    let stroke = Some((um(LINE_WIDTH), series.color));
                    let path = Path { steps, fill: None, stroke };
                    let rect = rect(plot.left, plot.top, plot.width(), plot.height());
                    out.push(Prim::Path { rect, path: path.into() });
                }
                for (i, p) in points.iter().enumerate() {
                    let Some((x, y)) = p else { continue };
                    let near = |j: Option<usize>| {
                        j.and_then(|j| points.get(j)).is_some_and(Option::is_some)
                    };
                    let alone = !near(i.checked_sub(1)) && !near(Some(i + 1));
                    if alone || slot >= DOT * 5.0 {
                        out.push(dot(*x, *y, series.color));
                    }
                    let Some(tag) = tags.get(s).and_then(|t| t[i].as_ref()) else { continue };
                    let height = tag.height().0 as f64;
                    if each_point {
                        put(out, tag, x - wide(tag) / 2.0, y - DOT - height, INK);
                    } else if points[i + 1..].iter().all(Option::is_none)
                        && taken.iter().all(|t| (t - y).abs() >= height * 0.9)
                    {
                        taken.push(*y);
                        put(out, tag, x + DOT + SPACE * 0.5, y - height / 2.0, INK);
                    }
                }
            }
        }
        if flat {
            out.push(fill(base - 100.0, plot.top, 200.0, plot.height(), AXIS));
        } else {
            out.push(fill(plot.left, base - 100.0, plot.width(), 200.0, AXIS));
        }
        Ok(())
    }

    /// The names left of horizontal bars, wrapped if the bars are far enough apart.
    fn names_beside(&mut self, l: &Labels, data: &Data, area: Area) -> Vec<Arc<ShapedText>> {
        let width = area.width() * 0.4;
        let slot = (area.height() - l.line * 1.5) / data.categories.len() as f64;
        let lines = ((slot / l.line) as usize).min(3);
        let mut names = Vec::with_capacity(data.categories.len());
        for name in &data.categories {
            let full = self.fit(name, l, f64::MAX);
            if wide(&full) <= width {
                names.push(full);
                continue;
            }
            let text = full.text.clone();
            let wrapped = self.shaper.shape(&text, &l.style, HAlign::Right, um(width));
            names.push(match wrapped.lines.len() <= lines {
                true => wrapped,
                false => self.fit(name, l, width),
            });
        }
        names
    }

    /// The names under a chart: on one line, else wrapped, else only some of them or shortened.
    fn names_below(
        &mut self,
        c: &CChart,
        l: &Labels,
        data: &Data,
        slot: f64,
    ) -> Vec<Option<Arc<ShapedText>>> {
        let room = slot * NAME_SHARE;
        let full: Vec<_> = data.categories.iter().map(|n| self.fit(n, l, f64::MAX)).collect();
        let longest = widest(&full);
        if longest <= room {
            return full.into_iter().map(Some).collect();
        }
        let words = data.categories.iter().flat_map(|n| n.split_whitespace());
        let word = words.map(|w| wide(&self.fit(w, l, f64::MAX))).fold(0.0, f64::max);
        if word <= room && !data.ordinal {
            let wrapped: Vec<_> = data
                .categories
                .iter()
                .zip(&full)
                .map(|(name, full)| match wide(full) <= room {
                    true => full.clone(),
                    false => {
                        self.shaper.shape(&name.as_str().into(), &l.style, HAlign::Center, um(room))
                    }
                })
                .collect();
            if wrapped.iter().all(|w| w.lines.len() <= 3) {
                return wrapped.into_iter().map(Some).collect();
            }
        }
        if !data.ordinal && c.form != ChartForm::Line {
            self.warn(l.name, "some names do not fit; a chart with horizontal bars has more room");
            if room >= l.line * 3.0 {
                return data.categories.iter().map(|n| Some(self.fit(n, l, room))).collect();
            }
        }
        let every = ((longest + l.line * 0.6) / slot).ceil().max(1.0) as usize;
        full.into_iter().enumerate().map(|(i, t)| (i % every == 0).then_some(t)).collect()
    }

    // Pies

    fn pie(
        &mut self,
        c: &CChart,
        l: &Labels,
        data: &Data,
        mut area: Area,
        out: &mut Vec<Prim>,
    ) -> std::result::Result<(), &'static str> {
        const SMALL: &str = "there is not enough room for the chart";
        let mut slices = Vec::with_capacity(data.series.len());
        let mut total = Decimal::ZERO;
        for series in &data.series {
            let Some(value) = series.values.first().copied().flatten() else { continue };
            if value < Decimal::ZERO {
                self.warn(l.name, "a pie cannot show negative values; they are left out");
            } else if value > Decimal::ZERO {
                total = total.checked_add(value).ok_or("the values are too large to add up")?;
                slices.push((series, value));
            }
        }
        if total.is_zero() {
            return Ok(());
        }

        // Shares are printed next to the slices, or in the legend where a slice is too thin.
        let share = |value: Decimal| number(value) / number(total);
        let mut entries = Vec::with_capacity(slices.len());
        let mut tags = Vec::with_capacity(slices.len());
        for (series, value) in &slices {
            let part = Value::Decimal(value / total);
            let thin = share(*value) < 0.035;
            let format = if thin { "P1" } else { "P0" };
            let percent = match self.outline {
                true => String::new(),
                false => self.locale.format(&part, format).unwrap_or_default(),
            };
            let mut entry = Entry::new(&series.label, series.color);
            if c.show_values && !self.outline {
                entry.number = format!(": {}", self.amount(c, l.name, *value));
            }
            if c.legend == Legend::None {
                let text = match self.outline {
                    true => entry.name,
                    false => format!("{}{}, {percent}", entry.name, entry.number),
                };
                tags.push(Some(self.fit(&text, l, area.width() * 0.3)));
            } else {
                tags.push((!thin).then(|| self.fit(&percent, l, area.width() * 0.3)));
                if thin {
                    entry.number = format!("{} ({percent})", entry.number);
                }
                entries.push(entry);
            }
        }
        self.legend(c.legend, &entries, l, &mut area, out);

        let widest = tags.iter().flatten().map(|t| wide(t)).fold(0.0, f64::max);
        let radius = ((area.width() / 2.0 - widest - SPACE)
            .min(area.height() / 2.0 - l.line * 1.1))
        .max(0.0);
        if radius < l.line {
            return Err(SMALL);
        }
        let centre = (area.left + area.width() / 2.0, area.top + area.height() / 2.0);
        let corner = (centre.0 - radius, centre.1 - radius);
        // Clockwise from the top.
        let at = |angle: f64, radius: f64| {
            (centre.0 + radius * angle.sin(), centre.1 - radius * angle.cos())
        };
        let mut angle = 0.0;
        let mut taken: Vec<Area> = Vec::new();
        for ((series, value), tag) in slices.iter().zip(&tags) {
            let sweep = share(*value) * std::f64::consts::TAU;
            let pieces = (sweep / std::f64::consts::FRAC_PI_2).ceil().max(1.0);
            let turn = sweep / pieces;
            // How far the control points of a curve sit from its ends.
            let pull = 4.0 / 3.0 * (turn / 4.0).tan() * radius;
            let local = |(x, y): (f64, f64)| point(x - corner.0, y - corner.1);
            let mut steps = Vec::new();
            if slices.len() > 1 {
                steps.extend([Step::Move(local(centre)), Step::Line(local(at(angle, radius)))]);
            } else {
                steps.push(Step::Move(local(at(angle, radius))));
            }
            for piece in 0..pieces as u32 {
                let a = angle + turn * f64::from(piece);
                let b = a + turn;
                let (p, q) = (at(a, radius), at(b, radius));
                steps.push(Step::Curve(
                    local((p.0 + pull * a.cos(), p.1 + pull * a.sin())),
                    local((q.0 - pull * b.cos(), q.1 - pull * b.sin())),
                    local(q),
                ));
            }
            steps.push(Step::Close);
            let stroke = (slices.len() > 1).then_some((um(GAP * 0.8), WHITE));
            let path = Path { steps, fill: Some(series.color), stroke };
            let rect = rect(corner.0, corner.1, radius * 2.0, radius * 2.0);
            out.push(Prim::Path { rect, path: path.into() });

            if let Some(tag) = tag {
                let middle = angle + sweep / 2.0;
                let (width, height) = (wide(tag), tag.height().0 as f64);
                let (x, y) = at(middle, radius + SPACE * 0.8);
                let left = x - width * (1.0 - middle.sin()) / 2.0;
                let top = y - height * (1.0 + middle.cos()) / 2.0;
                let spot = Area { left, top, right: left + width, bottom: top + height };
                let clash = taken.iter().any(|t| {
                    t.left < spot.right
                        && spot.left < t.right
                        && t.top < spot.bottom
                        && spot.top < t.bottom
                });
                if clash {
                    self.warn(l.name, "some labels of the pie do not fit");
                } else {
                    put(out, tag, left, top, INK);
                    taken.push(spot);
                }
            }
            angle += sweep;
        }
        Ok(())
    }
}

/// The part of a slot that a name may fill.
const NAME_SHARE: f64 = 0.92;

fn or_dash(text: String) -> String {
    if text.trim().is_empty() { "–".into() } else { text }
}

/// The smallest and largest number the axis has to cover.
fn extent(data: &Data, bars: bool, stacked: bool) -> Option<(Decimal, Decimal)> {
    let mut range: Option<(Decimal, Decimal)> = bars.then_some((Decimal::ZERO, Decimal::ZERO));
    let mut cover = |v: Decimal| {
        range = Some(range.map_or((v, v), |(low, high)| (low.min(v), high.max(v))));
    };
    if stacked {
        for i in 0..data.categories.len() {
            let (mut above, mut below) = (Decimal::ZERO, Decimal::ZERO);
            for value in data.series.iter().filter_map(|s| s.values[i]) {
                let total = if value > Decimal::ZERO { &mut above } else { &mut below };
                *total = total.checked_add(value)?;
            }
            cover(above);
            cover(below);
        }
    } else {
        data.series.iter().flat_map(|s| s.values.iter().flatten()).for_each(|v| cover(*v));
    }
    let (mut low, mut high) = range?;
    // Lines may leave zero out, but only when that shows much more detail.
    let half = Decimal::new(5, 1);
    if low > Decimal::ZERO && low <= high * half {
        low = Decimal::ZERO;
    }
    if high < Decimal::ZERO && high >= low * half {
        high = Decimal::ZERO;
    }
    Some((low, high))
}

// Drawing

fn number(value: Decimal) -> f64 {
    use rust_decimal::prelude::ToPrimitive;
    value.to_f64().unwrap_or_default()
}

fn um(value: f64) -> Um {
    Um(value.round() as i64)
}

fn point(x: f64, y: f64) -> Point {
    [um(x), um(y)]
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect::new(um(x), um(y), um(width), um(height))
}

fn fill(x: f64, y: f64, width: f64, height: f64, color: Color) -> Prim {
    Prim::Fill { rect: rect(x, y, width, height), color }
}

fn wide(text: &ShapedText) -> f64 {
    text.width().0 as f64
}

fn widest(texts: &[Arc<ShapedText>]) -> f64 {
    texts.iter().map(|t| wide(t)).fold(0.0, f64::max)
}

fn put(out: &mut Vec<Prim>, text: &Arc<ShapedText>, x: f64, y: f64, color: Color) {
    for (line, l) in text.lines.iter().enumerate() {
        let rect = Rect::new(um(x), um(y) + l.top, text.width(), l.height);
        out.push(Prim::Text { rect, text: text.clone(), line, color });
    }
}

/// White or dark text, whichever is easier to read on `color`.
fn ink_on(color: Color) -> Color {
    let luminance = |c: Color| {
        let [r, g, b] = c.0.map(|v| (f64::from(v) / 255.0).powf(2.2));
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let own = luminance(color) + 0.05;
    if 1.05 / own >= own / (luminance(INK) + 0.05) { WHITE } else { INK }
}

/// A bar from `a` to `b` along the axis of values. Only the end at `b` is rounded.
fn bar(flat: bool, offset: f64, thick: f64, a: f64, b: f64, round: f64, color: Color) -> Prim {
    let length = (b - a).abs();
    let r = round.min(thick / 3.0).min(length);
    let start = a.min(b);
    let rect = match flat {
        true => rect(start, offset, length, thick),
        false => rect(offset, start, thick, length),
    };
    if r < 50.0 {
        return Prim::Fill { rect, color };
    }
    let (from, to) = (a - start, b - start);
    let back = (from - to).signum();
    let at = |along: f64, across: f64| match flat {
        true => point(along, across),
        false => point(across, along),
    };
    // The control points that make a quarter circle.
    let near = r * 0.448;
    let steps = vec![
        Step::Move(at(from, 0.0)),
        Step::Line(at(to + back * r, 0.0)),
        Step::Curve(at(to + back * near, 0.0), at(to, near), at(to, r)),
        Step::Line(at(to, thick - r)),
        Step::Curve(at(to, thick - near), at(to + back * near, thick), at(to + back * r, thick)),
        Step::Line(at(from, thick)),
        Step::Close,
    ];
    Prim::Path { rect, path: Path { steps, fill: Some(color), stroke: None }.into() }
}

fn dot(x: f64, y: f64, color: Color) -> Prim {
    let (r, k) = (DOT, DOT * 0.552);
    let p = |dx: f64, dy: f64| point(r + dx, r + dy);
    let steps = vec![
        Step::Move(p(0.0, -r)),
        Step::Curve(p(k, -r), p(r, -k), p(r, 0.0)),
        Step::Curve(p(r, k), p(k, r), p(0.0, r)),
        Step::Curve(p(-k, r), p(-r, k), p(-r, 0.0)),
        Step::Curve(p(-r, -k), p(-k, -r), p(0.0, -r)),
        Step::Close,
    ];
    let path = Path { steps, fill: Some(color), stroke: Some((um(GAP), WHITE)) };
    Prim::Path { rect: rect(x - r, y - r, r * 2.0, r * 2.0), path: path.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticks(low: &str, high: &str, whole: bool, count: i64) -> Vec<String> {
        let axis = Axis::new(low.parse().unwrap(), high.parse().unwrap(), whole, count).unwrap();
        axis.ticks.iter().map(|t| t.normalize().to_string()).collect()
    }

    #[test]
    fn ticks_are_round_numbers() {
        assert_eq!(ticks("0", "87", true, 5), ["0", "20", "40", "60", "80", "100"]);
        assert_eq!(ticks("-30", "45", true, 4), ["-40", "-20", "0", "20", "40", "60"]);
        assert_eq!(ticks("0", "0.07", false, 4), ["0", "0.02", "0.04", "0.06", "0.08"]);
        // Whole numbers never get steps between them.
        assert_eq!(ticks("0", "2", true, 6), ["0", "1", "2"]);
        assert_eq!(ticks("0", "0", true, 5), ["0", "1"]);
        assert_eq!(ticks("0", "10", true, 1), ["0", "10"]);
    }

    #[test]
    fn extreme_values_do_not_panic() {
        assert!(Axis::new(Decimal::MIN, Decimal::MAX, true, 5).is_none());
        for (low, high) in [
            (Decimal::ZERO, Decimal::MAX),
            (Decimal::ZERO, Decimal::new(1, 28)),
            (Decimal::MAX - Decimal::ONE, Decimal::MAX),
            (Decimal::MAX, Decimal::MAX),
        ] {
            if let Some(axis) = Axis::new(low, high, false, 5) {
                assert!(axis.ticks.len() < 20);
            }
        }
    }
}
