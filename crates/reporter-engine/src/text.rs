//! Fonts, and shaping text into positioned glyphs.

use crate::display::Color;
use crate::units::Um;
use parley::fontique::{Blob, Collection, CollectionOptions, FontInfoOverride, SourceCache};
use parley::{
    Alignment, AlignmentOptions, FontContext, FontFamily, FontFamilyName, FontStyle, FontWeight,
    LayoutContext, LineHeight, OverflowWrap, StyleProperty,
};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

pub const SANS: &str = "Noto Sans";
pub const SERIF: &str = "Noto Serif";
pub const MONO: &str = "Noto Sans Mono";

macro_rules! bundled {
    ($($name:literal),* $(,)?) => {
        [$(include_bytes!(concat!("../../../assets/fonts/", $name, ".ttf")) as &'static [u8]),*]
    };
}

static BUNDLED: [&[u8]; 10] = bundled!(
    "NotoSans-Regular",
    "NotoSans-Bold",
    "NotoSans-Italic",
    "NotoSans-BoldItalic",
    "NotoSerif-Regular",
    "NotoSerif-Bold",
    "NotoSerif-Italic",
    "NotoSerif-BoldItalic",
    "NotoSansMono-Regular",
    "NotoSansMono-Bold",
);

/// The fonts reports may use. System fonts are never consulted.
#[derive(Clone)]
pub struct Fonts {
    collection: Collection,
    families: BTreeSet<String>,
}

impl Fonts {
    pub fn bundled() -> Self {
        let options = CollectionOptions { shared: false, system_fonts: false };
        let mut fonts = Fonts { collection: Collection::new(options), families: BTreeSet::new() };
        for data in BUNDLED {
            fonts.register(Blob::new(Arc::new(data)));
        }
        fonts
    }

    /// Adds a font file. Its families also serve as fallbacks for missing characters.
    pub fn add(&mut self, data: Vec<u8>) -> Result<(), String> {
        if self.register(Blob::new(Arc::new(data))) {
            Ok(())
        } else {
            Err("the file contains no usable font".into())
        }
    }

    fn register(&mut self, data: Blob<u8>) -> bool {
        let added = self.collection.register_fonts(data, None::<FontInfoOverride>);
        for (family, _) in &added {
            if let Some(name) = self.collection.family_name(*family) {
                self.families.insert(name.to_owned());
            }
        }
        !added.is_empty()
    }

    pub fn families(&self) -> impl Iterator<Item = &str> {
        self.families.iter().map(String::as_str)
    }

    pub fn has(&self, family: &str) -> bool {
        self.families.contains(family)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TextStyle {
    pub family: Arc<str>,
    /// Hundredths of a point.
    pub size: u32,
    pub bold: bool,
    pub italic: bool,
}

/// A part of a text with a look of its own.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Span {
    /// Where it ends in the text, in bytes. It starts where the one before ends.
    pub end: usize,
    pub style: TextStyle,
    pub color: Color,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HAlign {
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Debug)]
pub struct ShapedText {
    pub text: Arc<str>,
    pub lines: Vec<ShapedLine>,
    /// A character that no available font can draw.
    pub missing: Option<char>,
}

#[derive(Debug)]
pub struct ShapedLine {
    pub top: Um,
    pub height: Um,
    /// Points below the top of the line.
    pub baseline: f32,
    pub runs: Vec<GlyphRun>,
    range: std::ops::Range<usize>,
}

#[derive(Debug)]
pub struct GlyphRun {
    pub font: FontFace,
    pub size: f32,
    /// Points from the left edge of the text box.
    pub x: f32,
    pub glyphs: Vec<Glyph>,
    /// In a text made of parts. Otherwise all of it has the color it is drawn with.
    pub color: Option<Color>,
}

#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    pub id: u32,
    pub advance: f32,
    pub x: f32,
    pub y: f32,
    /// Byte range in the text, for copying text out of the PDF.
    pub start: u32,
    pub end: u32,
}

#[derive(Clone, Debug)]
pub struct FontFace {
    pub data: Blob<u8>,
    pub index: u32,
}

impl ShapedText {
    pub fn height(&self) -> Um {
        self.lines.last().map_or(Um::ZERO, |l| l.top + l.height)
    }

    /// The width of the widest line.
    pub fn width(&self) -> Um {
        let end = |r: &GlyphRun| r.glyphs.iter().map(|g| g.advance).sum::<f32>();
        let start = |l: &ShapedLine| l.runs.first().map_or(0.0, |r| r.x);
        let widths =
            self.lines.iter().map(|l| l.runs.last().map_or(0.0, |r| r.x + end(r)) - start(l));
        Um::from_pt_ceil(widths.fold(0.0, f32::max))
    }

    pub fn line_text(&self, line: usize) -> &str {
        self.text[self.lines[line].range.clone()].trim_end()
    }
}

#[derive(PartialEq, Eq, Hash)]
struct Key {
    text: Arc<str>,
    style: TextStyle,
    spans: Vec<Span>,
    align: HAlign,
    width: Um,
}

/// Bounds the memory held by the cache. Text still in use is shared, not copied.
const CACHE_ENTRIES: usize = 20_000;

pub struct Shaper {
    fonts: FontContext,
    fallbacks: Vec<String>,
    layouts: LayoutContext<Color>,
    cache: HashMap<Key, Arc<ShapedText>>,
}

impl Shaper {
    pub fn new(fonts: &Fonts) -> Self {
        Shaper {
            fonts: FontContext {
                collection: fonts.collection.clone(),
                source_cache: SourceCache::default(),
            },
            fallbacks: std::iter::once(SANS.to_owned())
                .chain(fonts.families().filter(|f| *f != SANS).map(str::to_owned))
                .collect(),
            layouts: LayoutContext::new(),
            cache: HashMap::new(),
        }
    }

    /// Wraps text to `width`.
    pub fn shape(
        &mut self,
        text: &Arc<str>,
        style: &TextStyle,
        align: HAlign,
        width: Um,
    ) -> Arc<ShapedText> {
        self.shape_parts(text, style, Vec::new(), align, width)
    }

    /// Like `shape`, for a text with several looks. There are spans for all of it, or none.
    pub fn shape_parts(
        &mut self,
        text: &Arc<str>,
        style: &TextStyle,
        spans: Vec<Span>,
        align: HAlign,
        width: Um,
    ) -> Arc<ShapedText> {
        let key = Key { text: text.clone(), style: style.clone(), spans, align, width };
        if let Some(shaped) = self.cache.get(&key) {
            return shaped.clone();
        }
        let shaped = Arc::new(self.layout(text, style, &key.spans, align, width));
        if self.cache.len() >= CACHE_ENTRIES {
            self.cache.clear();
        }
        self.cache.insert(key, shaped.clone());
        shaped
    }

    fn layout(
        &mut self,
        text: &Arc<str>,
        style: &TextStyle,
        spans: &[Span],
        align: HAlign,
        width: Um,
    ) -> ShapedText {
        if text.is_empty() {
            return ShapedText { text: text.clone(), lines: Vec::new(), missing: None };
        }
        let size = style.size as f32 / 100.0;
        let fallbacks = &self.fallbacks;
        let families = |first| {
            let all = std::iter::once(first).chain(fallbacks.iter().map(String::as_str));
            let all = all.map(|f| FontFamilyName::Named(Cow::Borrowed(f))).collect();
            StyleProperty::FontFamily(FontFamily::List(Cow::Owned(all)))
        };
        let mut builder = self.layouts.ranged_builder(&mut self.fonts, text, 1.0, false);
        builder.push_default(families(&style.family));
        builder.push_default(StyleProperty::FontSize(size));
        // Fixed, so that a fallback font does not change the spacing of a table.
        builder.push_default(StyleProperty::LineHeight(LineHeight::FontSizeRelative(1.25)));
        builder.push_default(StyleProperty::OverflowWrap(OverflowWrap::Anywhere));
        if style.bold {
            builder.push_default(StyleProperty::FontWeight(FontWeight::BOLD));
        }
        if style.italic {
            builder.push_default(StyleProperty::FontStyle(FontStyle::Italic));
        }
        let mut start = 0;
        for span in spans {
            let (range, style) = (start..span.end, &span.style);
            start = span.end;
            if range.is_empty() {
                continue;
            }
            let weight = if style.bold { FontWeight::BOLD } else { FontWeight::NORMAL };
            let slope = if style.italic { FontStyle::Italic } else { FontStyle::Normal };
            builder.push(families(&style.family), range.clone());
            builder.push(StyleProperty::FontSize(style.size as f32 / 100.0), range.clone());
            builder.push(StyleProperty::FontWeight(weight), range.clone());
            builder.push(StyleProperty::FontStyle(slope), range.clone());
            builder.push(StyleProperty::Brush(span.color), range);
        }
        let mut layout = builder.build(text);
        let alignment = match align {
            HAlign::Left => Alignment::Left,
            HAlign::Center => Alignment::Center,
            HAlign::Right => Alignment::Right,
            HAlign::Justify => Alignment::Justify,
        };
        layout.set_alignment(alignment, AlignmentOptions::default());
        layout.break_all_lines(Some(width.to_pt().max(1.0)));

        let mut missing = None;
        let mut top = Um::ZERO;
        let mut lines = Vec::with_capacity(layout.len());
        for line in layout.lines() {
            let metrics = line.metrics();
            let height = Um::from_pt_ceil(metrics.line_height);
            let mut x = metrics.offset;
            let mut runs = Vec::new();
            for run in line.runs() {
                let font = run.font();
                let font = FontFace { data: font.data.clone(), index: font.index };
                let begin = |x, color| GlyphRun {
                    font: font.clone(),
                    size: run.font_size(),
                    x,
                    glyphs: Vec::new(),
                    color,
                };
                let mut part: Option<GlyphRun> = None;
                for cluster in run.visual_clusters() {
                    let range = cluster.text_range();
                    let color = (!spans.is_empty()).then(|| cluster.style().brush);
                    // One font can go on through several colors.
                    if let Some(done) = part.take_if(|p| p.color != color) {
                        runs.push(done);
                    }
                    let glyphs = &mut part.get_or_insert_with(|| begin(x, color)).glyphs;
                    if cluster.is_ligature_continuation() {
                        if let Some(last) = glyphs.last_mut() {
                            last.end = last.end.max(range.end as u32);
                            last.start = last.start.min(range.start as u32);
                        }
                        continue;
                    }
                    for glyph in cluster.glyphs() {
                        if glyph.id == 0 && missing.is_none() {
                            missing = text[range.clone()].chars().find(|c| !c.is_control());
                        }
                        glyphs.push(Glyph {
                            id: glyph.id,
                            advance: glyph.advance,
                            x: glyph.x,
                            y: glyph.y,
                            start: range.start as u32,
                            end: range.end as u32,
                        });
                        x += glyph.advance;
                    }
                }
                // A new line has nothing to draw.
                runs.extend(part.filter(|p| !p.glyphs.is_empty()));
            }
            lines.push(ShapedLine {
                top,
                height,
                baseline: metrics.baseline - metrics.block_min_coord,
                runs,
                range: line.text_range(),
            });
            top += height;
        }
        ShapedText { text: text.clone(), lines, missing }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(text: &str, align: HAlign, width: Um) -> Arc<ShapedText> {
        let style = TextStyle { family: SANS.into(), size: 1000, bold: false, italic: false };
        Shaper::new(&Fonts::bundled()).shape(&text.into(), &style, align, width)
    }

    fn end(run: &GlyphRun) -> f32 {
        run.x + run.glyphs.iter().map(|g| g.advance).sum::<f32>()
    }

    #[test]
    fn wraps_and_aligns() {
        let width = Um::mm(40);
        let right = shape("1,234.50", HAlign::Right, width);
        assert_eq!(right.lines.len(), 1);
        let run = &right.lines[0].runs[0];
        assert!((end(run) - width.to_pt()).abs() < 0.1, "{} {}", end(run), width.to_pt());
        assert!(run.x > 50.0);

        let long =
            shape("several words that cannot fit on one line of this width", HAlign::Left, width);
        assert!(long.lines.len() > 1);
        assert!(long.lines.iter().all(|l| end(&l.runs[0]) <= width.to_pt() + 5.0));
        assert_eq!(long.lines[1].top, long.lines[0].height);

        let word = shape(&"x".repeat(200), HAlign::Left, width);
        assert!(word.lines.len() > 1, "a long word must break");
        assert_eq!(shape("a\nb", HAlign::Left, width).lines.len(), 2);
    }

    #[test]
    fn reports_missing_characters() {
        assert_eq!(shape("héllo €", HAlign::Left, Um::mm(40)).missing, None);
        assert_eq!(shape("a 漢", HAlign::Left, Um::mm(40)).missing, Some('漢'));
    }

    #[test]
    fn rejects_files_that_are_not_fonts() {
        assert!(Fonts::bundled().add(b"not a font".to_vec()).is_err());
        assert!(Fonts::bundled().has(MONO) && !Fonts::bundled().has("Arial"));
    }
}
