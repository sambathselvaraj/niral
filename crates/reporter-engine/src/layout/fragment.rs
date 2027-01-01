use crate::display::{Color, Prim, Rect};
use crate::units::Um;
use std::sync::Arc;

/// Laid-out content that has not been placed on a page. Coordinates start at zero.
#[derive(Clone, Debug, Default)]
pub(super) struct Fragment {
    pub height: Um,
    pub prims: Vec<Prim>,
    /// From where to where a page should not end, such as in the middle of a table row.
    pub keeps: Vec<(Um, Um)>,
    /// From the top down.
    pub heads: Vec<Head>,
}

/// The heading of a table, to print again where a page starts between `from` and `to`.
#[derive(Clone, Debug)]
pub(super) struct Head {
    pub from: Um,
    pub to: Um,
    pub x: Um,
    pub height: Um,
    pub prims: Arc<[Prim]>,
}

impl Fragment {
    pub fn fill(&mut self, rect: Rect, color: Color) {
        if rect.width > Um::ZERO && rect.height > Um::ZERO {
            self.prims.push(Prim::Fill { rect, color });
        }
    }

    pub fn add(&mut self, other: Fragment, x: Um, y: Um) {
        self.prims.extend(shifted(other.prims, x, y));
        self.keeps.extend(other.keeps.into_iter().map(|(from, to)| (from + y, to + y)));
        self.heads.extend(other.heads.into_iter().map(|h| Head {
            from: h.from + y,
            to: h.to + y,
            x: h.x + x,
            ..h
        }));
    }

    /// The lowest place at or above `limit` where a page can end without cutting through a
    /// line of text, a picture, or a row that is no taller than `longest`. Returns `from` when
    /// there is none.
    fn break_before(&self, from: Um, limit: Um, longest: Um) -> Um {
        let rows = self.keeps.iter().filter(|(from, to)| *to - *from <= longest);
        let mut at = limit;
        loop {
            let crossed = self
                .prims
                .iter()
                .filter(|p| !matches!(p, Prim::Fill { .. }))
                .map(|p| (p.rect().y, p.rect().bottom()))
                .chain(rows.clone().copied())
                .filter(|(top, bottom)| *top < at && *bottom > at)
                .map(|(top, _)| top)
                .min();
            match crossed {
                Some(top) if top > from => at = top,
                Some(_) => return from,
                None => return at,
            }
        }
    }

    /// The part between two heights, moved to the top. Fills are cut; anything else belongs
    /// to the part it starts in.
    pub fn slice(&self, from: Um, to: Um) -> Fragment {
        let prims = self.prims.iter().filter_map(|p| {
            let r = *p.rect();
            let mut p = p.clone();
            if let Prim::Fill { rect, .. } = &mut p {
                let (top, bottom) = (r.y.max(from), r.bottom().min(to));
                if top >= bottom {
                    return None;
                }
                rect.y = top;
                rect.height = bottom - top;
            } else if r.y < from || r.y >= to {
                return None;
            }
            p.rect_mut().y -= from;
            Some(p)
        });
        Fragment { height: to - from, prims: prims.collect(), ..Fragment::default() }
    }

    /// How tall the headings are that belong above what starts at `at`.
    fn headed(&self, at: Um) -> Um {
        self.heads.iter().filter(|h| h.from <= at && at < h.to).map(|h| h.height).sum()
    }

    /// Those headings at the bottom of a strip, with what surrounds them, such as a border.
    fn strip(&self, at: Um, height: Um) -> Fragment {
        let mut out = Fragment { height, ..Fragment::default() };
        for p in &self.prims {
            if let Prim::Fill { rect, color } = p
                && rect.y < at
                && rect.bottom() > at
            {
                out.fill(Rect { y: Um::ZERO, height, ..*rect }, *color);
            }
        }
        let mut y = height - self.headed(at);
        for head in self.heads.iter().filter(|h| h.from <= at && at < h.to) {
            out.prims.extend(shifted(head.prims.to_vec(), head.x, y));
            y += head.height;
        }
        out
    }

    /// Drops lines and pictures that would stick out below `height`.
    pub fn clip(mut self, height: Um) -> Fragment {
        self.prims.retain(|p| matches!(p, Prim::Fill { .. }) || p.rect().bottom() <= height);
        self
    }
}

/// Where to end a page that started at `from` and has room down to `limit`. `parts` stand side
/// by side. Returns `from` if the next page should have all of it, except if this one is `fresh`.
pub(super) fn cut(parts: &[Fragment], from: Um, limit: Um, page: Um, fresh: bool) -> Um {
    let lowest = |longest: Um| {
        let mut to = limit;
        loop {
            let each = parts.iter().map(|p| p.break_before(from, to, longest));
            let next = each.min().unwrap_or(to);
            if next == to {
                return to;
            }
            to = next;
        }
    };
    let to = lowest(page);
    if to > from || !fresh {
        return to;
    }
    // Something has to give: first the rows, then the lines of text.
    match lowest(Um::ZERO) {
        to if to > from => to,
        _ => limit,
    }
}

/// The headings to print again on a page that starts at `at`, one strip for each part. There are
/// none if they would take up more than half of `room`.
pub(super) fn strips(parts: &[Fragment], at: Um, room: Um) -> Option<(Um, Vec<Fragment>)> {
    let height = parts.iter().map(|p| p.headed(at)).max()?;
    (height > Um::ZERO && height <= Um(room.0 / 2))
        .then(|| (height, parts.iter().map(|p| p.strip(at, height)).collect()))
}

pub(super) fn shifted(prims: Vec<Prim>, x: Um, y: Um) -> impl Iterator<Item = Prim> {
    prims.into_iter().map(move |mut p| {
        let rect = p.rect_mut();
        rect.x += x;
        rect.y += y;
        p
    })
}

/// A position in the flow: a page and a height on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Cursor {
    pub page: usize,
    pub y: Um,
}

/// The body area of every page. A page wider than the paper spills onto extra sheets.
pub(super) struct Pager {
    pub width: Um,
    pub height: Um,
    /// By page, then by sheet across.
    pub pages: Vec<Vec<Vec<Prim>>>,
    /// A single page without an end, for what is in a cell. It is divided later, with its row.
    pub endless: bool,
    /// What to remember for that.
    pub keeps: Vec<(Um, Um)>,
    pub heads: Vec<Head>,
}

impl Pager {
    pub fn new(width: Um, height: Um) -> Self {
        let pages = vec![vec![Vec::new()]];
        Pager { width, height, pages, endless: false, keeps: Vec::new(), heads: Vec::new() }
    }

    pub fn endless(width: Um) -> Self {
        Pager { endless: true, ..Pager::new(width, Um(i64::MAX / 8)) }
    }

    /// What was placed on an endless page, down to `height`.
    pub fn into_fragment(mut self, height: Um) -> Fragment {
        let prims = std::mem::take(self.sheet(0, 0));
        self.heads.sort_by_key(|h| h.from);
        Fragment { height, prims, keeps: self.keeps, heads: self.heads }
    }

    pub fn sheet(&mut self, page: usize, across: usize) -> &mut Vec<Prim> {
        if self.pages.len() <= page {
            self.pages.resize_with(page + 1, || vec![Vec::new()]);
        }
        let sheets = &mut self.pages[page];
        if sheets.len() <= across {
            sheets.resize_with(across + 1, Vec::new);
        }
        &mut sheets[across]
    }

    /// Draws a fragment that fits on a page, and remembers where an endless one can be divided.
    pub fn put(&mut self, mut fragment: Fragment, across: usize, x: Um, at: Cursor) {
        if !self.endless {
            fragment.keeps.clear();
            fragment.heads.clear();
        }
        let mut moved = Fragment::default();
        moved.add(fragment, x, at.y);
        self.sheet(at.page, across).extend(moved.prims);
        self.keeps.extend(moved.keeps);
        self.heads.extend(moved.heads);
    }

    /// Moves down from a cursor, carrying whole pages over.
    pub fn advance(&self, from: Cursor, by: Um) -> Cursor {
        let y = from.y + by;
        Cursor { page: from.page + (y.0 / self.height.0) as usize, y: Um(y.0 % self.height.0) }
    }

    /// Places a fragment, moving it to the next page or splitting it if it does not fit.
    /// Returns where it starts and ends.
    pub fn place(&mut self, fragment: Fragment, x: Um, at: Cursor) -> (Cursor, Cursor) {
        let height = fragment.height;
        let mut at = at;
        if height <= self.height {
            if at.y + height > self.height {
                at = Cursor { page: at.page + 1, y: Um::ZERO };
            }
            if self.endless {
                self.keeps.push((at.y, at.y + height));
            }
            self.put(fragment, 0, x, at);
            return (at, Cursor { page: at.page, y: at.y + height });
        }
        let start = at;
        let parts = [fragment];
        let [fragment] = &parts;
        let mut from = Um::ZERO;
        let mut fresh = at.y == Um::ZERO;
        loop {
            let limit = from + self.height - at.y;
            if height <= limit {
                let part = fragment.slice(from, height);
                self.sheet(at.page, 0).extend(shifted(part.prims, x, at.y));
                return (start, Cursor { page: at.page, y: at.y + height - from });
            }
            let to = cut(&parts, from, limit, self.height, fresh);
            if to > from {
                let part = fragment.slice(from, to);
                self.sheet(at.page, 0).extend(shifted(part.prims, x, at.y));
                from = to;
            }
            at = Cursor { page: at.page + 1, y: Um::ZERO };
            fresh = true;
            if let Some((height, strips)) = strips(&parts, from, self.height) {
                for strip in strips {
                    self.sheet(at.page, 0).extend(shifted(strip.prims, x, at.y));
                }
                at.y += height;
            }
        }
    }
}
