// Places on the page and snapping while dragging, in micrometres and free of the screen.
import type { Report } from "../types";

export interface Box {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface Guides {
  x: number[];
  y: number[];
}

/** How much of the body fits on one page, between the page header and footer. */
export function bodyRoom({ page, page_header, page_footer }: Report): number {
  const taken = page.margin_top + page_header.height + page_footer.height + page.margin_bottom;
  return Math.max(0, page.height - taken);
}

const GRID = 1000;

/** The lines other components and the container offer to line up with. */
export function guidesFrom(others: Box[], container: { width: number; height: number }): Guides {
  const guides: Guides = { x: [0, container.width], y: [0, container.height] };
  for (const b of others) {
    guides.x.push(b.x, b.x + b.width / 2, b.x + b.width);
    guides.y.push(b.y, b.y + b.height / 2, b.y + b.height);
  }
  return guides;
}

/** Finds how far to shift so that one of `edges` meets a line, or the grid if none is near. */
function snapAxis(edges: number[], lines: number[], reach: number) {
  let best: { shift: number; line: number } | null = null;
  for (const edge of edges) {
    for (const line of lines) {
      const shift = line - edge;
      if (Math.abs(shift) <= reach && (!best || Math.abs(shift) < Math.abs(best.shift))) {
        best = { shift, line };
      }
    }
  }
  if (best) return best;
  const edge = edges[0] ?? 0;
  return { shift: Math.round(edge / GRID) * GRID - edge, line: null };
}

export interface Snapped {
  box: Box;
  /** Lines to show, where something met. */
  lines: { x: number | null; y: number | null };
}

export function snapMove(box: Box, guides: Guides, reach: number): Snapped {
  const x = snapAxis([box.x, box.x + box.width / 2, box.x + box.width], guides.x, reach);
  const y = snapAxis([box.y, box.y + box.height / 2, box.y + box.height], guides.y, reach);
  return {
    box: { ...box, x: box.x + x.shift, y: box.y + y.shift },
    lines: { x: x.line, y: y.line },
  };
}

/** The corner or side being dragged: any of `n`, `s`, `e` and `w`. */
export type Handle = "n" | "s" | "e" | "w" | "ne" | "nw" | "se" | "sw";

const SMALLEST = 1000;

/** Moves the sides named by `handle`, leaving the opposite ones where they are. */
export function resize(
  box: Box,
  handle: Handle,
  dx: number,
  dy: number,
  guides: Guides | null,
  reach: number,
  flat: boolean,
): Snapped {
  let [left, top, right, bottom] = [box.x, box.y, box.x + box.width, box.y + box.height];
  const lines: Snapped["lines"] = { x: null, y: null };
  const snap = (value: number, axis: "x" | "y") => {
    if (!guides) return value;
    const found = snapAxis([value], guides[axis], reach);
    lines[axis] = found.line;
    return value + found.shift;
  };
  // A line may be perfectly flat; anything else keeps some size.
  const least = flat ? 0 : SMALLEST;
  if (handle.includes("w")) left = Math.max(0, Math.min(snap(left + dx, "x"), right - least));
  if (handle.includes("e")) right = Math.max(snap(right + dx, "x"), left + least);
  if (handle.includes("n")) top = Math.max(0, Math.min(snap(top + dy, "y"), bottom - least));
  if (handle.includes("s")) bottom = Math.max(snap(bottom + dy, "y"), top + least);
  const round = Math.round;
  return {
    box: {
      x: round(left),
      y: round(top),
      width: round(right) - round(left),
      height: round(bottom) - round(top),
    },
    lines,
  };
}
