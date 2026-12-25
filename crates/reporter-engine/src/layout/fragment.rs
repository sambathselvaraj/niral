use crate::display::{Color, Prim, Rect};
use crate::units::Um;

/// Laid-out content that has not been placed on a page. Coordinates start at zero.
#[derive(Clone, Debug, Default)]
pub(super) struct Fragment {
    pub height: Um,
    pub prims: Vec<Prim>,
}

impl Fragment {
    pub fn fill(&mut self, rect: Rect, color: Color) {
        if rect.width > Um::ZERO && rect.height > Um::ZERO {
            self.prims.push(Prim::Fill { rect, color });
        }
    }

    pub fn add(&mut self, other: Fragment, x: Um, y: Um) {
        self.prims.extend(shifted(other.prims, x, y));
    }

    /// The lowest place at or above `limit` where a page can end without cutting through a
    /// line of text or a picture. Returns `from` when there is none.
    pub fn break_before(&self, from: Um, limit: Um) -> Um {
        let mut at = limit;
        loop {
            let crossed = self
                .prims
                .iter()
                .filter(|p| !matches!(p, Prim::Fill { .. }))
                .map(Prim::rect)
                .filter(|r| r.y < at && r.bottom() > at)
                .map(|r| r.y)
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
        Fragment { height: to - from, prims: prims.collect() }
    }

    /// Drops lines and pictures that would stick out below `height`.
    pub fn clip(mut self, height: Um) -> Fragment {
        self.prims.retain(|p| matches!(p, Prim::Fill { .. }) || p.rect().bottom() <= height);
        self
    }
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
}

impl Pager {
    pub fn new(width: Um, height: Um) -> Self {
        Pager { width, height, pages: vec![vec![Vec::new()]] }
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
            self.sheet(at.page, 0).extend(shifted(fragment.prims, x, at.y));
            return (at, Cursor { page: at.page, y: at.y + height });
        }
        let start = at;
        let mut from = Um::ZERO;
        loop {
            let limit = from + self.height - at.y;
            if height <= limit {
                let part = fragment.slice(from, height);
                self.sheet(at.page, 0).extend(shifted(part.prims, x, at.y));
                return (start, Cursor { page: at.page, y: at.y + height - from });
            }
            let mut to = fragment.break_before(from, limit);
            if to == from && at.y == Um::ZERO {
                to = limit;
            }
            if to > from {
                let part = fragment.slice(from, to);
                self.sheet(at.page, 0).extend(shifted(part.prims, x, at.y));
                from = to;
            }
            at = Cursor { page: at.page + 1, y: Um::ZERO };
        }
    }
}
