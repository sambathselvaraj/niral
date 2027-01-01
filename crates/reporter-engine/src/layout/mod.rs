//! Evaluates a compiled report against its data and arranges the result on pages.

mod chart;
mod export;
mod fragment;
mod subreport;
mod tablix;

use crate::RenderError;
use crate::barcode;
use crate::compile::{
    CBorders, CChart, CItem, CKind, CPart, CProp, CReport, CStyle, CTablix, CText,
};
use crate::control::{Control, Stop};
use crate::display::{Color, DisplayList, Page, Prim, Rect};
use crate::expr::{Context, EvalError, Expr, Scripts};
use crate::format::Locale;
use crate::image::ImageData;
use crate::model::{Align, Fit, PageSetup, Report, VAlign};
use crate::text::{HAlign, SANS, ShapedText, Shaper, Span, TextStyle};
use crate::units::Um;
use crate::value::Value;
use fragment::{Cursor, Fragment, Pager, shifted};
use rust_decimal::Decimal;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// Something the reader of a report should know about, without stopping it.
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Warning {
    pub component: String,
    pub message: String,
    /// How many times it happened.
    pub count: usize,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum LayoutError {
    #[error(transparent)]
    Stop(#[from] Stop),
    #[error("the report is longer than {MAX_PAGES} pages")]
    TooLong,
    #[error("the tables have too many cells")]
    TooManyCells,
    /// From a report inside this one.
    #[error(transparent)]
    Inner(Box<RenderError>),
}

type Result<T> = std::result::Result<T, LayoutError>;

pub(crate) use chart::MAX_SERIES;
use chart::{GRID, SOFT_INK};
pub(crate) use export::{Cell, Look, MAX_CELLS, Sheet};
pub(crate) use subreport::Around;

pub const MAX_PAGES: usize = 20_000;

pub(crate) struct Renderer<'a> {
    scripts: &'a Scripts,
    locale: &'a Locale,
    control: &'a Control,
    assets: &'a HashMap<String, Arc<Vec<u8>>>,
    shaper: &'a mut Shaper,
    /// Where to get the reports inside this one.
    around: Around<'a>,
    /// The last few of them, because the same one can be there many times.
    opened: VecDeque<(String, Arc<subreport::Inner>)>,
    /// There is no data. Names of fields are printed in its place.
    outline: bool,
    images: HashMap<Arc<str>, Option<Arc<ImageData>>>,
    warnings: Vec<Warning>,
    warning_index: HashMap<(String, String), usize>,
    /// By the address of the chart in the compiled report.
    chart_plans: HashMap<*const CChart, Arc<chart::Plan>>,
    /// How many cells an export holds so far.
    cells: usize,
    /// What the table being exported belongs to, and the sheets of the tables in others.
    leads: Vec<export::Lead>,
    inner: Vec<Sheet>,
}

/// Content together with the box drawn around it. The final height comes later, because a
/// cell is as tall as its row.
struct Boxed {
    background: Option<Color>,
    border: [Option<(Um, Color)>; 4],
    valign: VAlign,
    padding: Um,
    content: Content,
}

enum Content {
    Fragment(Fragment),
    /// These two stretch to the box.
    Image(Arc<ImageData>, Fit),
    Bars(barcode::Bars, bool),
}

impl Boxed {
    fn plain(content: Content) -> Self {
        Boxed {
            background: None,
            border: [None; 4],
            valign: VAlign::Top,
            padding: Um::ZERO,
            content,
        }
    }

    /// Where the first row of a table in it ends, with the headings above it.
    fn first_keep(&self) -> Option<Um> {
        let Content::Fragment(f) = &self.content else { return None };
        Some(f.keeps.iter().map(|(_, to)| *to).min()? + self.padding)
    }

    fn min_height(&self) -> Um {
        match &self.content {
            Content::Fragment(f) if f.height > Um::ZERO => f.height + self.padding + self.padding,
            _ => Um::ZERO,
        }
    }

    fn draw(&self, width: Um, height: Um) -> Fragment {
        let mut out = Fragment { height, ..Fragment::default() };
        if let Some(color) = self.background {
            out.fill(Rect::new(Um::ZERO, Um::ZERO, width, height), color);
        }
        match &self.content {
            Content::Fragment(f) => {
                let spare = (height - f.height - self.padding - self.padding).max(Um::ZERO);
                let y = match self.valign {
                    VAlign::Top => Um::ZERO,
                    VAlign::Middle => Um(spare.0 / 2),
                    VAlign::Bottom => spare,
                };
                out.add(f.clone(), self.padding, self.padding + y);
            }
            Content::Image(image, fit) => {
                let mut rect = Rect::new(Um::ZERO, Um::ZERO, width, height);
                if *fit == Fit::Contain {
                    rect = centred(rect, i64::from(image.width), i64::from(image.height));
                }
                if rect.width > Um::ZERO && rect.height > Um::ZERO {
                    out.prims.push(Prim::Image { rect, image: image.clone() });
                }
            }
            Content::Bars(bars, square) => {
                let mut rect = Rect::new(Um::ZERO, Um::ZERO, width, height);
                if *square {
                    rect = centred(rect, 1, 1);
                }
                out.prims.push(Prim::Bars { rect, bars: bars.clone() });
            }
        }
        draw_borders(&mut out, &self.border, width, Um::ZERO, height, true, true);
        out
    }
}

/// The largest rectangle of the given proportions inside `outer`.
fn centred(outer: Rect, width: i64, height: i64) -> Rect {
    let w = outer.width.0.min(outer.height.0 * width / height.max(1));
    let h = outer.height.0.min(outer.width.0 * height / width.max(1));
    let (x, y) = ((outer.width.0 - w) / 2, (outer.height.0 - h) / 2);
    Rect::new(outer.x + Um(x), outer.y + Um(y), Um(w), Um(h))
}

/// Borders are filled rectangles centred on the edge, so neighbouring cells overlap neatly.
fn draw_borders(
    out: &mut Fragment,
    border: &[Option<(Um, Color)>; 4],
    width: Um,
    top: Um,
    bottom: Um,
    draw_top: bool,
    draw_bottom: bool,
) {
    let [t, r, b, l] = border;
    let half = |w: Um| Um(w.0 / 2);
    if let (Some((w, c)), true) = (t, draw_top) {
        out.fill(Rect::new(-half(*w), top - half(*w), width + *w, *w), *c);
    }
    if let (Some((w, c)), true) = (b, draw_bottom) {
        out.fill(Rect::new(-half(*w), bottom - half(*w), width + *w, *w), *c);
    }
    if let Some((w, c)) = l {
        out.fill(Rect::new(-half(*w), top, *w, bottom - top), *c);
    }
    if let Some((w, c)) = r {
        out.fill(Rect::new(width - half(*w), top, *w, bottom - top), *c);
    }
}

/// Types a property expression can produce.
trait FromValue: Sized + Clone {
    const EXPECTED: &'static str;
    fn from_value(value: &Value) -> Option<Self>;
}

impl FromValue for bool {
    const EXPECTED: &'static str = "true or false";
    fn from_value(value: &Value) -> Option<Self> {
        match value {
            Value::Bool(b) => Some(*b),
            Value::Null => Some(false),
            _ => None,
        }
    }
}

impl FromValue for f32 {
    const EXPECTED: &'static str = "a font size between 1 and 500";
    fn from_value(value: &Value) -> Option<Self> {
        let size: f32 = value.as_decimal()?.to_string().parse().ok()?;
        (1.0..=500.0).contains(&size).then_some(size)
    }
}

impl FromValue for Decimal {
    const EXPECTED: &'static str = "a number";
    fn from_value(value: &Value) -> Option<Self> {
        value.as_decimal()
    }
}

impl FromValue for Color {
    const EXPECTED: &'static str = "a colour such as #336699";
    fn from_value(value: &Value) -> Option<Self> {
        match value {
            Value::Text(t) => Color::parse(t),
            _ => None,
        }
    }
}

impl FromValue for Arc<str> {
    const EXPECTED: &'static str = "text";
    fn from_value(value: &Value) -> Option<Self> {
        Some(match value {
            Value::Text(t) => t.clone(),
            other => other.to_plain_text().into(),
        })
    }
}

impl<'a> Renderer<'a> {
    pub fn new(
        scripts: &'a Scripts,
        locale: &'a Locale,
        control: &'a Control,
        assets: &'a HashMap<String, Arc<Vec<u8>>>,
        shaper: &'a mut Shaper,
        around: Around<'a>,
        outline: bool,
    ) -> Self {
        Renderer {
            scripts,
            locale,
            control,
            assets,
            shaper,
            around,
            opened: VecDeque::new(),
            outline,
            images: HashMap::new(),
            warnings: Vec::new(),
            cells: 0,
            leads: Vec::new(),
            inner: Vec::new(),
            warning_index: HashMap::new(),
            chart_plans: HashMap::new(),
        }
    }

    pub fn run(
        mut self,
        report: &Report,
        compiled: &CReport,
        context: &Context,
    ) -> Result<(DisplayList, Vec<Warning>)> {
        let page = &report.page;
        let width = page.width - page.margin_left - page.margin_right;
        let height = page.height
            - page.margin_top
            - page.margin_bottom
            - report.page_header.height
            - report.page_footer.height;
        let mut pager = Pager::new(width, height);
        let top = Cursor { page: 0, y: Um::ZERO };
        self.flow(&mut pager, &compiled.body, context, top, Um::ZERO)?;

        let total: usize = pager.pages.iter().map(Vec::len).sum();
        if total > MAX_PAGES {
            return Err(LayoutError::TooLong);
        }
        let mut pages = Vec::with_capacity(total);
        for body in pager.pages.into_iter().flatten() {
            self.control.check()?;
            let mut context = context.clone();
            context.page = Some((pages.len() as u32 + 1, total as u32));
            pages.push(self.page(report, compiled, page, body, height, &context)?);
        }
        let list = DisplayList { width: page.width, height: page.height, pages };
        Ok((list, self.warnings))
    }

    fn page(
        &mut self,
        report: &Report,
        compiled: &CReport,
        setup: &PageSetup,
        body: Vec<Prim>,
        body_height: Um,
        context: &Context,
    ) -> Result<Page> {
        let left = setup.margin_left;
        let body_top = setup.margin_top + report.page_header.height;
        let header = self.stack(&compiled.header, context)?;
        let footer = self.stack(&compiled.footer, context)?;
        for (what, height, limit) in [
            ("Page header", header.height, report.page_header.height),
            ("Page footer", footer.height, report.page_footer.height),
        ] {
            if height > limit {
                self.warn(what, "the content is taller than the section");
            }
        }
        let mut prims: Vec<Prim> = shifted(header.prims, left, setup.margin_top).collect();
        prims.extend(shifted(body, left, body_top));
        prims.extend(shifted(footer.prims, left, body_top + body_height));
        Ok(Page { prims })
    }

    fn warn(&mut self, component: &str, message: &str) {
        self.warn_times(component, message, 1);
    }

    fn warn_times(&mut self, component: &str, message: &str, count: usize) {
        let key = (component.to_owned(), message.to_owned());
        if let Some(i) = self.warning_index.get(&key) {
            self.warnings[*i].count += count;
            return;
        }
        self.warning_index.insert(key, self.warnings.len());
        self.warnings.push(Warning { component: component.into(), message: message.into(), count });
    }

    fn check_characters(&mut self, shaped: &ShapedText, component: &str) {
        if let Some(c) = shaped.missing {
            self.warn(component, &format!("no installed font can show \"{c}\""));
        }
    }

    /// Evaluates an expression. A failure becomes a warning and `None`.
    fn value(&mut self, expr: &Expr, context: &Context, component: &str) -> Result<Option<Value>> {
        if self.outline && expr.uses_data() {
            return Ok(None);
        }
        match self.scripts.eval(expr, context) {
            Ok(value) => Ok(Some(value)),
            Err(EvalError::Stop(stop)) => Err(stop.into()),
            Err(EvalError::Expr(e)) => {
                self.warn(component, &e.to_string());
                Ok(None)
            }
        }
    }

    fn prop<T: FromValue>(
        &mut self,
        prop: &CProp<T>,
        context: &Context,
        component: &str,
        fallback: T,
    ) -> Result<T> {
        let expr = match prop {
            CProp::Fixed(value) => return Ok(value.clone()),
            CProp::Expr(expr) => expr,
        };
        let Some(value) = self.value(expr, context, component)? else { return Ok(fallback) };
        Ok(T::from_value(&value).unwrap_or_else(|| {
            let text = value.to_plain_text();
            self.warn(component, &format!("\"{text}\" is not {}", T::EXPECTED));
            fallback
        }))
    }

    fn borders(
        &mut self,
        borders: &CBorders,
        context: &Context,
        component: &str,
    ) -> Result<[Option<(Um, Color)>; 4]> {
        let mut out = [None; 4];
        for (side, border) in out.iter_mut().zip(borders) {
            if let Some((width, color)) = border {
                *side = Some((*width, self.prop(color, context, component, Color::default())?));
            }
        }
        Ok(out)
    }

    fn background(
        &mut self,
        background: &Option<CProp<Color>>,
        context: &Context,
        component: &str,
    ) -> Result<Option<Color>> {
        match background {
            Some(CProp::Fixed(color)) => Ok(Some(*color)),
            // An expression can return null for "no background".
            Some(CProp::Expr(expr)) => match self.value(expr, context, component)? {
                None | Some(Value::Null) => Ok(None),
                Some(value) => {
                    let color = Color::from_value(&value);
                    if color.is_none() {
                        let text = value.to_plain_text();
                        self.warn(component, &format!("\"{text}\" is not {}", Color::EXPECTED));
                    }
                    Ok(color)
                }
            },
            None => Ok(None),
        }
    }

    /// The value of a text and how it reads, with the length of each part. No value means that
    /// something failed.
    fn text_value(
        &mut self,
        t: &CText,
        context: &Context,
        component: &str,
    ) -> Result<(Option<Value>, Arc<str>, Vec<usize>)> {
        if let [only] = &t.parts[..] {
            let (value, text) = self.part_value(only, context, component)?;
            let length = text.len();
            return Ok((value, text, vec![length]));
        }
        let mut all = String::new();
        let mut lengths = Vec::with_capacity(t.parts.len());
        for part in &t.parts {
            let (_, text) = self.part_value(part, context, component)?;
            all.push_str(&text);
            lengths.push(text.len());
        }
        let all: Arc<str> = all.into();
        Ok((Some(Value::Text(all.clone())), all, lengths))
    }

    fn part_value(
        &mut self,
        t: &CPart,
        context: &Context,
        component: &str,
    ) -> Result<(Option<Value>, Arc<str>)> {
        let expr = match &t.text {
            CProp::Fixed(text) => return Ok((Some(Value::Text(text.clone())), text.clone())),
            CProp::Expr(expr) => expr,
        };
        if let Some(stand_in) = self.stand_in(&t.text) {
            let mut kind = t.format.chars();
            let number = match (kind.next(), kind.as_str()) {
                (None, _) => expr.is_total(),
                (Some('N' | 'C' | 'P' | 'F'), places) => places.parse::<u8>().is_ok(),
                _ => t.format.contains(['0', '#']),
            };
            // Only its kind matters, which decides about the alignment.
            return Ok((number.then_some(Value::Int(0)), stand_in));
        }
        let failed = (None, if self.outline { "[…]" } else { "#Error" }.into());
        let Some(value) = self.value(expr, context, component)? else { return Ok(failed) };
        if let (Value::Text(text), true) = (&value, self.outline || t.format.is_empty()) {
            let text = text.clone();
            return Ok((Some(value), text));
        }
        match self.locale.format(&value, &t.format) {
            Ok(text) => Ok((Some(value), text.into())),
            Err(message) => {
                self.warn(component, &message);
                Ok(failed)
            }
        }
    }

    /// What an outline prints in place of something that depends on data.
    fn stand_in(&self, prop: &CProp<Arc<str>>) -> Option<Arc<str>> {
        match prop {
            CProp::Expr(expr) if self.outline && expr.uses_data() => Some(expr.stand_in().into()),
            _ => None,
        }
    }

    /// An empty box with a name in it, for a picture that depends on data.
    fn stand_in_box(&mut self, name: &str, width: Um) -> Boxed {
        let style = TextStyle { family: SANS.into(), size: 800, bold: false, italic: false };
        let text = self.one_line(name, &style, width.0 as f64);
        let shaped = self.shaper.shape(&text.text, &style, HAlign::Center, width);
        let (rect, color) = (Rect::new(Um::ZERO, Um::ZERO, width, shaped.height()), SOFT_INK);
        let prims = vec![Prim::Text { rect, text: shaped.clone(), line: 0, color }];
        Boxed {
            background: Some(GRID),
            valign: VAlign::Middle,
            ..Boxed::plain(Content::Fragment(Fragment {
                height: shaped.height(),
                prims,
                ..Fragment::default()
            }))
        }
    }

    fn text(&mut self, t: &CText, width: Um, context: &Context, component: &str) -> Result<Boxed> {
        let (value, text, lengths) = self.text_value(t, context, component)?;
        let is_number = matches!(value, Some(Value::Int(_) | Value::Decimal(_)));
        let s: &CStyle = &t.style;
        let align = match s.align {
            Align::Auto if is_number => HAlign::Right,
            Align::Auto | Align::Left => HAlign::Left,
            Align::Center => HAlign::Center,
            Align::Right => HAlign::Right,
            Align::Justify => HAlign::Justify,
        };
        let background = self.background(&s.background, context, component)?;
        let border = self.borders(&s.border, context, component)?;
        let mut content = Fragment::default();
        if !text.is_empty() {
            let style = TextStyle {
                family: s.family.clone(),
                size: (self.prop(&s.size, context, component, 9.0)? * 100.0).round() as u32,
                bold: self.prop(&s.bold, context, component, false)?,
                italic: self.prop(&s.italic, context, component, false)?,
            };
            let color = self.prop(&s.color, context, component, Color::default())?;
            let width = width - s.padding - s.padding;
            let mut spans = Vec::new();
            let mut end = 0;
            for (part, length) in t.parts.iter().zip(lengths) {
                end += length;
                let looks = part.family.is_some()
                    || part.size.is_some()
                    || part.bold.is_some()
                    || part.italic.is_some()
                    || part.color.is_some();
                if t.parts.len() == 1 && !looks {
                    break;
                }
                let (style, color) = self.part_look(part, &style, color, context, component)?;
                spans.push(Span { end, style, color });
            }
            let whole = spans.is_empty();
            let mut shaped = self.shaper.shape_parts(&text, &style, spans, align, width);
            // The name of a field can be longer than what will be there, and must not make
            // its row taller.
            if whole && shaped.lines.len() > 1 && self.stand_in(&t.parts[0].text).is_some() {
                let short = self.one_line(&text, &style, width.0 as f64);
                shaped = self.shaper.shape(&short.text, &style, align, width);
            }
            self.check_characters(&shaped, component);
            content.height = shaped.height();
            content.prims = (0..shaped.lines.len())
                .map(|line| Prim::Text {
                    rect: Rect::new(
                        Um::ZERO,
                        shaped.lines[line].top,
                        width,
                        shaped.lines[line].height,
                    ),
                    text: shaped.clone(),
                    line,
                    color,
                })
                .collect();
        }
        Ok(Boxed {
            background,
            border,
            valign: s.valign,
            padding: s.padding,
            content: Content::Fragment(content),
        })
    }

    /// The look of one part, given that of the whole text.
    fn part_look(
        &mut self,
        part: &CPart,
        whole: &TextStyle,
        color: Color,
        context: &Context,
        component: &str,
    ) -> Result<(TextStyle, Color)> {
        let mut style = whole.clone();
        if let Some(family) = &part.family {
            style.family = family.clone();
        }
        if let Some(size) = &part.size {
            style.size = (self.prop(size, context, component, 9.0)? * 100.0).round() as u32;
        }
        if let Some(bold) = &part.bold {
            style.bold = self.prop(bold, context, component, false)?;
        }
        if let Some(italic) = &part.italic {
            style.italic = self.prop(italic, context, component, false)?;
        }
        let color = match &part.color {
            Some(own) => self.prop(own, context, component, color)?,
            None => color,
        };
        Ok((style, color))
    }

    fn image(&mut self, source: &Arc<str>, component: &str) -> Option<Arc<ImageData>> {
        if let Some(known) = self.images.get(source) {
            return known.clone();
        }
        let loaded = if source.starts_with("data:") {
            ImageData::from_data_uri(source)
        } else {
            match self.assets.get(&**source) {
                Some(bytes) => ImageData::new(bytes.clone()),
                None => Err(format!("there is no image \"{source}\"")),
            }
        };
        let image = match loaded {
            Ok(image) => Some(Arc::new(image)),
            Err(message) => {
                self.warn(component, &message);
                None
            }
        };
        self.images.insert(source.clone(), image.clone());
        image
    }

    /// Evaluates any component except a line or a chart, to a known width.
    fn boxed(&mut self, kind: &CKind, width: Um, context: &Context, name: &str) -> Result<Boxed> {
        Ok(match kind {
            CKind::Text(t) => self.text(t, width, context, name)?,
            CKind::Rectangle(r) => {
                let content = self.stack(&r.items, context)?;
                Boxed {
                    background: self.background(&r.background, context, name)?,
                    border: self.borders(&r.border, context, name)?,
                    ..Boxed::plain(Content::Fragment(content))
                }
            }
            CKind::Image { source: prop, .. } | CKind::Barcode { value: prop, .. }
                if self.stand_in(prop).is_some() =>
            {
                let name = self.stand_in(prop).unwrap_or_default();
                self.stand_in_box(&name, width)
            }
            CKind::Image { source, fit } => {
                let source = self.prop(source, context, name, "".into())?;
                let image = if source.is_empty() { None } else { self.image(&source, name) };
                Boxed::plain(match image {
                    Some(image) => Content::Image(image, *fit),
                    None => Content::Fragment(Fragment::default()),
                })
            }
            CKind::Barcode { value, symbology } => {
                let value = self.prop(value, context, name, "".into())?;
                let bars = if value.is_empty() {
                    None
                } else {
                    barcode::encode(*symbology, &value)
                        .map_err(|message| self.warn(name, &message))
                        .ok()
                };
                Boxed::plain(match bars {
                    Some(bars) => Content::Bars(bars, *symbology == crate::model::Symbology::Qr),
                    None => Content::Fragment(Fragment::default()),
                })
            }
            CKind::Tablix(t) => {
                Boxed::plain(Content::Fragment(self.nested(t, width, context, name)?))
            }
            CKind::Subreport(s) => Boxed::plain(Content::Fragment(match self.outline {
                true => {
                    self.report_stand_in(name, Rect::new(Um::ZERO, Um::ZERO, width, Um::mm(10)))
                }
                false => self.nested_report(s, width, context, name)?,
            })),
            // Compilation rejects these as the content of a cell.
            CKind::Line { .. } | CKind::Chart(_) => {
                Boxed::plain(Content::Fragment(Fragment::default()))
            }
        })
    }

    /// A table that is not directly on the page.
    fn nested(
        &mut self,
        t: &CTablix,
        width: Um,
        context: &Context,
        name: &str,
    ) -> Result<Fragment> {
        let mut pager = Pager::endless(width);
        let top = Cursor { page: 0, y: Um::ZERO };
        let end = self.tablix(&mut pager, t, name, context, top, Um::ZERO)?;
        Ok(pager.into_fragment(end.y))
    }

    fn item(&mut self, item: &CItem, context: &Context) -> Result<Fragment> {
        if let CKind::Line { thickness, color } = &item.kind {
            let color = self.prop(color, context, &item.name, Color::default())?;
            let rect = Rect::new(Um::ZERO, Um::ZERO, item.rect.width, item.rect.height);
            let prims = vec![Prim::Stroke { rect, thickness: *thickness, color }];
            return Ok(Fragment { height: item.rect.height, prims, ..Fragment::default() });
        }
        if matches!(item.kind, CKind::Subreport(_)) && self.outline {
            return Ok(self.report_stand_in(&item.name, item.rect));
        }
        if let CKind::Chart(chart) = &item.kind {
            let prims =
                self.chart(chart, &item.name, context, item.rect.width, item.rect.height)?;
            let rect = Rect::new(Um::ZERO, Um::ZERO, item.rect.width, item.rect.height);
            let prims = vec![Prim::Group { rect, prims: prims.into() }];
            return Ok(Fragment { height: item.rect.height, prims, ..Fragment::default() });
        }
        let boxed = self.boxed(&item.kind, item.rect.width, context, &item.name)?;
        Ok(boxed.draw(item.rect.width, boxed.min_height().max(item.rect.height)))
    }

    /// Lays out items that will not be split between pages on their own. An item that grows
    /// pushes down everything that was designed to be below it.
    fn stack(&mut self, items: &[CItem], context: &Context) -> Result<Fragment> {
        let mut drawn: Vec<Option<(Um, Fragment)>> = Vec::new();
        drawn.resize_with(items.len(), || None);
        for i in top_down(items) {
            let item = &items[i];
            if !self.prop(&item.visible, context, &item.name, true)? {
                continue;
            }
            let fragment = self.item(item, context)?;
            let pushed = blockers(items, i)
                .filter_map(|b| {
                    let (y, above) = drawn[b].as_ref()?;
                    Some(*y + above.height - items[b].rect.bottom())
                })
                .max()
                .unwrap_or(Um::ZERO)
                .max(Um::ZERO);
            drawn[i] = Some((item.rect.y + pushed, fragment));
        }
        let mut out = Fragment::default();
        for (item, placed) in items.iter().zip(drawn) {
            if let Some((y, fragment)) = placed {
                out.height = out.height.max(y + fragment.height);
                out.add(fragment, item.rect.x, y);
            }
        }
        Ok(out)
    }

    /// Lays out items across pages, starting at `origin`. Returns where the lowest one ends.
    fn flow(
        &mut self,
        pager: &mut Pager,
        items: &[CItem],
        context: &Context,
        origin: Cursor,
        x: Um,
    ) -> Result<Cursor> {
        let mut ends: Vec<Option<Cursor>> = vec![None; items.len()];
        let mut lowest = origin;
        // What was designed at height `top` goes to `origin`.
        let (mut origin, mut top) = (origin, Um::ZERO);
        let mut empty = true;
        for i in top_down(items) {
            self.control.check()?;
            let item = &items[i];
            if !self.prop(&item.visible, context, &item.name, true)? {
                continue;
            }
            if item.new_page && !pager.endless {
                if !empty {
                    origin = Cursor { page: lowest.page + 1, y: Um::ZERO };
                    lowest = origin;
                    ends.fill(None);
                }
                top = item.rect.y;
            }
            empty = false;
            let designed = pager.advance(origin, item.rect.y - top);
            let at = blockers(items, i)
                .filter_map(|b| Some(pager.advance(ends[b]?, item.rect.y - items[b].rect.bottom())))
                .fold(designed, Cursor::max);
            let x = x + item.rect.x;
            let end = match &item.kind {
                CKind::Tablix(t) => self.tablix(pager, t, &item.name, context, at, x)?,
                CKind::Subreport(s) if !self.outline => {
                    self.report(pager, s, &item.name, context, at, x)?
                }
                CKind::Rectangle(r) if export::holds_rows(&item.kind) => {
                    let background = self.background(&r.background, context, &item.name)?;
                    let border = self.borders(&r.border, context, &item.name)?;
                    let before = pager.sheet(at.page, 0).len();
                    let end = self.flow(pager, &r.items, context, at, x)?;
                    let end = if end.page == at.page {
                        Cursor { y: end.y.max((at.y + item.rect.height).min(pager.height)), ..end }
                    } else {
                        end
                    };
                    frame(pager, background, &border, (at, end), before, x, item.rect.width);
                    end
                }
                _ => {
                    if x + item.rect.width > pager.width + Um(100) {
                        self.warn(&item.name, "it extends past the right margin");
                    }
                    let fragment = self.item(item, context)?;
                    pager.place(fragment, x, at).1
                }
            };
            if pager.pages.len() > MAX_PAGES {
                return Err(LayoutError::TooLong);
            }
            lowest = lowest.max(end);
            ends[i] = Some(end);
        }
        Ok(lowest)
    }
}

/// Draws the background and border of a rectangle whose content ran over several pages.
fn frame(
    pager: &mut Pager,
    background: Option<Color>,
    border: &[Option<(Um, Color)>; 4],
    (start, end): (Cursor, Cursor),
    before: usize,
    x: Um,
    width: Um,
) {
    for page in start.page..=end.page {
        let top = if page == start.page { start.y } else { Um::ZERO };
        let bottom = if page == end.page { end.y } else { pager.height };
        let mut back = Fragment::default();
        if let Some(color) = background {
            back.fill(Rect::new(Um::ZERO, top, width, bottom - top), color);
        }
        let mut front = Fragment::default();
        let (first, last) = (page == start.page, page == end.page);
        draw_borders(&mut front, border, width, top, bottom, first, last);
        let sheet = pager.sheet(page, 0);
        let under = if first { before } else { 0 };
        sheet.splice(under..under, shifted(back.prims, x, Um::ZERO));
        sheet.extend(shifted(front.prims, x, Um::ZERO));
    }
}

fn top_down(items: &[CItem]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|i| items[*i].rect.y);
    order
}

/// The items designed to end at or above the top of item `i`.
fn blockers(items: &[CItem], i: usize) -> impl Iterator<Item = usize> + '_ {
    let top = items[i].rect.y;
    (0..items.len()).filter(move |b| *b != i && items[*b].rect.bottom() <= top)
}
