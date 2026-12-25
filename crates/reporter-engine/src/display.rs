//! Positioned drawing instructions: the output of layout and the input of rendering.

use crate::image::ImageData;
use crate::text::ShapedText;
use crate::units::Um;
use std::fmt::Write;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Color(pub [u8; 3]);

impl Color {
    /// Parses `#rrggbb`, `#rgb` or a basic colour name.
    pub fn parse(text: &str) -> Option<Color> {
        let named = match text {
            "black" => [0, 0, 0],
            "white" => [255, 255, 255],
            "red" => [208, 32, 32],
            "green" => [24, 128, 56],
            "blue" => [32, 80, 200],
            "orange" => [216, 112, 0],
            "yellow" => [240, 200, 0],
            "gray" | "grey" => [128, 128, 128],
            _ => {
                let hex = text.strip_prefix('#')?;
                if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return None;
                }
                let value = u32::from_str_radix(hex, 16).ok()?;
                match hex.len() {
                    6 => [(value >> 16) as u8, (value >> 8) as u8, value as u8],
                    3 => [value >> 8, value >> 4, value].map(|n| (n as u8 & 15) * 17),
                    _ => return None,
                }
            }
        };
        Some(Color(named))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: Um,
    pub y: Um,
    pub width: Um,
    pub height: Um,
}

impl Rect {
    pub fn new(x: Um, y: Um, width: Um, height: Um) -> Self {
        Rect { x, y, width, height }
    }

    pub fn bottom(&self) -> Um {
        self.y + self.height
    }
}

#[derive(Clone, Debug)]
pub enum Prim {
    /// Fills and borders. The only primitive that may be cut by a page break.
    Fill {
        rect: Rect,
        color: Color,
    },
    /// One line of shaped text. `rect` is the line's box.
    Text {
        rect: Rect,
        text: Arc<ShapedText>,
        line: usize,
        color: Color,
    },
    /// From the top-left to the bottom-right corner of `rect`.
    Stroke {
        rect: Rect,
        thickness: Um,
        color: Color,
    },
    Image {
        rect: Rect,
        image: Arc<ImageData>,
    },
    /// Black bars, as fractions of `rect`: x, y, width, height.
    Bars {
        rect: Rect,
        bars: Arc<[[f32; 4]]>,
    },
    /// A shape with positions relative to the corner of `rect`.
    Path {
        rect: Rect,
        path: Arc<Path>,
    },
    /// Drawings that belong together and are never split between pages. Their positions are
    /// relative to the corner of `rect`.
    Group {
        rect: Rect,
        prims: Arc<[Prim]>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Path {
    pub steps: Vec<Step>,
    pub fill: Option<Color>,
    /// Drawn with round ends and corners.
    pub stroke: Option<(Um, Color)>,
}

pub type Point = [Um; 2];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Move(Point),
    Line(Point),
    /// Two control points and the end.
    Curve(Point, Point, Point),
    Close,
}

impl Prim {
    /// Visits this primitive, or everything in it if it is a group, placed on the page.
    pub fn each(&self, visit: &mut impl FnMut(&Prim)) {
        let Prim::Group { rect, prims } = self else { return visit(self) };
        for prim in prims.iter() {
            let mut prim = prim.clone();
            let inner = prim.rect_mut();
            inner.x += rect.x;
            inner.y += rect.y;
            prim.each(visit);
        }
    }

    pub fn rect(&self) -> &Rect {
        match self {
            Prim::Fill { rect, .. }
            | Prim::Text { rect, .. }
            | Prim::Stroke { rect, .. }
            | Prim::Image { rect, .. }
            | Prim::Bars { rect, .. }
            | Prim::Path { rect, .. }
            | Prim::Group { rect, .. } => rect,
        }
    }

    pub fn rect_mut(&mut self) -> &mut Rect {
        match self {
            Prim::Fill { rect, .. }
            | Prim::Text { rect, .. }
            | Prim::Stroke { rect, .. }
            | Prim::Image { rect, .. }
            | Prim::Bars { rect, .. }
            | Prim::Path { rect, .. }
            | Prim::Group { rect, .. } => rect,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Page {
    pub prims: Vec<Prim>,
}

#[derive(Clone, Debug, Default)]
pub struct DisplayList {
    pub width: Um,
    pub height: Um,
    pub pages: Vec<Page>,
}

impl DisplayList {
    /// A readable listing for tests, in tenths of a millimetre.
    pub fn dump(&self) -> String {
        let mut out = String::new();
        for (i, page) in self.pages.iter().enumerate() {
            let _ = writeln!(out, "page {}", i + 1);
            page.prims.iter().for_each(|p| p.each(&mut |prim| dump_prim(&mut out, prim)));
        }
        out
    }
}

fn dump_prim(out: &mut String, prim: &Prim) {
    let r = prim.rect();
    let [x, y, w, h] = [r.x, r.y, r.width, r.height].map(|u| (u.0 + 50).div_euclid(100));
    let _ = write!(out, "  {x},{y} {w}x{h} ");
    let _ = match prim {
        Prim::Fill { color: Color([r, g, b]), .. } => writeln!(out, "fill #{r:02x}{g:02x}{b:02x}"),
        Prim::Text { text, line, .. } => writeln!(out, "{:?}", text.line_text(*line)),
        Prim::Stroke { .. } => writeln!(out, "stroke"),
        Prim::Image { image, .. } => writeln!(out, "image {}x{}", image.width, image.height),
        Prim::Bars { bars, .. } => writeln!(out, "bars {}", bars.len()),
        Prim::Path { path, .. } => {
            let Color([r, g, b]) = path.fill.or(path.stroke.map(|(_, c)| c)).unwrap_or_default();
            writeln!(out, "path {} #{r:02x}{g:02x}{b:02x}", path.steps.len())
        }
        Prim::Group { prims, .. } => writeln!(out, "group {}", prims.len()),
    };
}
