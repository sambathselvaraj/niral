//! Writes a display list as a PDF.

use crate::display::{Color, DisplayList, Prim, Rect, Step};
use crate::image::{ImageData, ImageFormat};
use crate::text::{GlyphRun, ShapedText};
use crate::units::Um;
use chrono::{DateTime, Datelike, Timelike, Utc};
use krilla::color::rgb;
use krilla::geom::{Path, PathBuilder, Point, Size, Transform};
use krilla::image::Image;
use krilla::num::NormalizedF32;
use krilla::page::PageSettings;
use krilla::paint::{Fill, LineCap, LineJoin, Stroke};
use krilla::surface::Surface;
use krilla::text::{Font, GlyphId, KrillaGlyph};
use std::collections::HashMap;
use std::sync::Arc;

pub struct Info<'a> {
    pub title: &'a str,
    pub language: &'a str,
    pub created: DateTime<Utc>,
}

#[derive(Default)]
struct Resources {
    /// Keyed by the identity of the font data and the index within it.
    fonts: HashMap<(u64, u32), Font>,
    images: HashMap<*const ImageData, Image>,
}

pub fn write(list: &DisplayList, info: &Info) -> Result<Vec<u8>, String> {
    let mut document = krilla::Document::new();
    let mut resources = Resources::default();
    let size = PageSettings::from_wh(list.width.to_pt(), list.height.to_pt())
        .ok_or("the page size is not valid")?;
    for page in &list.pages {
        let mut target = document.start_page_with(size.clone());
        let mut surface = target.surface();
        for prim in &page.prims {
            let mut result = Ok(());
            prim.each(&mut |prim| {
                if result.is_ok() {
                    result = draw(&mut surface, &mut resources, prim);
                }
            });
            result?;
        }
        surface.finish();
        target.finish();
    }
    let c = info.created;
    let created = krilla::metadata::DateTime::new(c.year().clamp(0, 9999) as u16)
        .month(c.month() as u8)
        .day(c.day() as u8)
        .hour(c.hour() as u8)
        .minute(c.minute() as u8)
        .second(c.second() as u8)
        .utc_offset_hour(0)
        .utc_offset_minute(0);
    document.set_metadata(
        krilla::metadata::Metadata::new()
            .title(info.title.to_owned())
            .language(info.language.to_owned())
            .creator("Niral".to_owned())
            .creation_date(created),
    );
    document.finish().map_err(|e| format!("the PDF could not be written: {e:?}"))
}

fn draw(surface: &mut Surface, resources: &mut Resources, prim: &Prim) -> Result<(), String> {
    match prim {
        Prim::Fill { rect, color } => {
            if let Some(path) = rect_path(std::iter::once(points(rect))) {
                fill(surface, *color);
                surface.draw_path(&path);
            }
        }
        Prim::Text { rect, text, line, color } => {
            let line = &text.lines[*line];
            let y = rect.y.to_pt() + line.baseline;
            for run in &line.runs {
                fill(surface, run.color.unwrap_or(*color));
                draw_run(surface, resources, text, run, rect.x.to_pt() + run.x, y)?;
            }
        }
        Prim::Stroke { rect, thickness, color } => {
            let [x, y, w, h] = points(rect);
            let mut path = PathBuilder::new();
            path.move_to(x, y);
            path.line_to(x + w, y + h);
            if let Some(path) = path.finish() {
                surface.set_fill(None);
                surface.set_stroke(Some(Stroke {
                    paint: paint(*color),
                    width: thickness.to_pt(),
                    ..Default::default()
                }));
                surface.draw_path(&path);
                surface.set_stroke(None);
            }
        }
        Prim::Path { rect, path } => {
            let at = |[x, y]: [Um; 2]| ((rect.x + x).to_pt(), (rect.y + y).to_pt());
            let mut builder = PathBuilder::new();
            for step in &path.steps {
                match *step {
                    Step::Move(p) => {
                        let (x, y) = at(p);
                        builder.move_to(x, y);
                    }
                    Step::Line(p) => {
                        let (x, y) = at(p);
                        builder.line_to(x, y);
                    }
                    Step::Curve(a, b, p) => {
                        let ((x1, y1), (x2, y2), (x, y)) = (at(a), at(b), at(p));
                        builder.cubic_to(x1, y1, x2, y2, x, y);
                    }
                    Step::Close => builder.close(),
                }
            }
            if let Some(shape) = builder.finish() {
                match path.fill {
                    Some(color) => fill(surface, color),
                    None => surface.set_fill(None),
                }
                surface.set_stroke(path.stroke.map(|(width, color)| Stroke {
                    paint: paint(color),
                    width: width.to_pt(),
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                }));
                surface.draw_path(&shape);
                surface.set_stroke(None);
            }
        }
        // Drawn through its contents.
        Prim::Group { .. } => {}
        Prim::Bars { rect, bars } => {
            let [x, y, w, h] = points(rect);
            let bars = bars.iter().map(|b| [x + b[0] * w, y + b[1] * h, b[2] * w, b[3] * h]);
            if let Some(path) = rect_path(bars) {
                fill(surface, Color::default());
                surface.draw_path(&path);
            }
        }
        Prim::Image { rect, image } => {
            let decoded = match resources.images.get(&Arc::as_ptr(image)) {
                Some(decoded) => decoded.clone(),
                None => {
                    let data = image.bytes.clone().into();
                    let decoded = match image.format {
                        ImageFormat::Png => Image::from_png(data, true),
                        ImageFormat::Jpeg => Image::from_jpeg(data, true),
                    }?;
                    resources.images.insert(Arc::as_ptr(image), decoded.clone());
                    decoded
                }
            };
            let [x, y, w, h] = points(rect);
            if let Some(size) = Size::from_wh(w, h) {
                surface.push_transform(&Transform::from_translate(x, y));
                surface.draw_image(decoded, size);
                surface.pop();
            }
        }
    }
    Ok(())
}

fn draw_run(
    surface: &mut Surface,
    resources: &mut Resources,
    text: &ShapedText,
    run: &GlyphRun,
    x: f32,
    y: f32,
) -> Result<(), String> {
    let key = (run.font.data.id(), run.font.index);
    let font = match resources.fonts.get(&key) {
        Some(font) => font.clone(),
        None => {
            let data: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(run.font.data.clone());
            let font = Font::new(data.into(), run.font.index).ok_or("a font cannot be read")?;
            resources.fonts.insert(key, font.clone());
            font
        }
    };
    let glyphs: Vec<_> = run
        .glyphs
        .iter()
        .map(|g| {
            KrillaGlyph::new(
                GlyphId::new(g.id),
                g.advance / run.size,
                g.x / run.size,
                g.y / run.size,
                0.0,
                g.start as usize..g.end as usize,
                None,
            )
        })
        .collect();
    surface.draw_glyphs(Point::from_xy(x, y), &glyphs, font, &text.text, run.size, false);
    Ok(())
}

fn paint(color: Color) -> krilla::paint::Paint {
    let Color([r, g, b]) = color;
    rgb::Color::new(r, g, b).into()
}

fn fill(surface: &mut Surface, color: Color) {
    let opacity = NormalizedF32::ONE;
    surface.set_fill(Some(Fill { paint: paint(color), opacity, rule: Default::default() }));
}

fn points(rect: &Rect) -> [f32; 4] {
    [rect.x, rect.y, rect.width, rect.height].map(Um::to_pt)
}

fn rect_path(rects: impl Iterator<Item = [f32; 4]>) -> Option<Path> {
    let mut path = PathBuilder::new();
    for [x, y, w, h] in rects {
        if let Some(rect) = krilla::geom::Rect::from_xywh(x, y, w, h) {
            path.push_rect(rect);
        }
    }
    path.finish()
}
