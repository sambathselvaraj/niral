import { expect, it } from "vitest";
import { bodyRoom, guidesFrom, resize, snapMove } from "./geometry";
import { mm, newReport } from "./model";

const box = { x: 10_300, y: 20_600, width: 30_000, height: 10_000 };
const guides = guidesFrom([{ x: 50_000, y: 0, width: 10_000, height: 5000 }], { width: 180_000, height: 100_000 });

it("snaps to the grid when nothing is near", () => {
  const { box: b, lines } = snapMove(box, guides, 500);
  expect([b.x, b.y, lines]).toEqual([10_000, 21_000, { x: null, y: null }]);
});

it("prefers lining up with another component", () => {
  // Its right edge is 300 away from the neighbour's left edge.
  const { box: b, lines } = snapMove({ ...box, x: 19_700 }, guides, 500);
  expect([b.x, lines.x]).toEqual([20_000, 50_000]);
});

it("resizes only the dragged sides and never inside out", () => {
  expect(resize(box, "se", 1000, 2000, null, 0, false).box).toEqual({ ...box, width: 31_000, height: 12_000 });
  expect(resize(box, "nw", 99_000, 0, null, 0, false).box).toMatchObject({ x: 39_300, width: 1000 });
  expect(resize(box, "w", -99_000, 0, null, 0, false).box).toMatchObject({ x: 0, width: 40_300 });
  expect(resize({ ...box, height: 0 }, "s", 0, -500, null, 0, true).box.height).toBe(0);
});

it("gives the body what the margins, page header and footer leave of the page", () => {
  const report = newReport("R");
  expect(bodyRoom(report)).toBe(mm(297 - 15 - 15 - 10 - 15));
  report.page.height = mm(210);
  report.page_header.height = 0;
  expect(bodyRoom(report)).toBe(mm(210 - 15 - 10 - 15));
  report.page_footer.height = mm(500);
  expect(bodyRoom(report)).toBe(0);
});
