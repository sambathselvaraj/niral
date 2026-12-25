import { beforeEach, expect, it } from "vitest";
import { findItem, newItem, newKind, newReport } from "./model";
import * as s from "./store";

const state = () => s.useDesigner.getState();

beforeEach(() => {
  const report = newReport("R");
  report.body.items.push(newItem(report, newKind("text")));
  s.open("1", report, { id: "1", baseVersion: 1 });
});

it("undoes and redoes, and knows when there is something to save", () => {
  expect(s.isDirty(state())).toBe(false);
  s.editItem("Text", (i) => (i.x = 5));
  s.editItem("Text", (i) => (i.x = 9));
  expect(s.isDirty(state())).toBe(true);
  s.undo();
  expect(findItem(state().report, "Text")?.item.x).toBe(5);
  s.redo();
  expect(findItem(state().report, "Text")?.item.x).toBe(9);
  s.undo();
  s.undo();
  s.undo();
  expect(s.isDirty(state())).toBe(false);
  // A new change ends what could be redone.
  s.editItem("Text", (i) => (i.y = 1));
  expect(state().future).toEqual([]);
});

it("undoes a run of small changes together", () => {
  s.select({ items: ["Text"] });
  s.nudge(100, 0);
  s.nudge(100, 0);
  s.nudge(0, 100);
  expect(state().past.length).toBe(1);
  // Changing nothing is not a step.
  s.edit(() => {});
  expect(state().past.length).toBe(1);
});

it("copies, pastes and deletes, and never selects what is gone", () => {
  s.select({ items: ["Text"] });
  s.copySelection();
  s.paste();
  expect(state().selection.items).toEqual(["Text 2"]);
  s.undo();
  expect(state().selection.items).toEqual([]);
  s.select({ items: ["Text"] });
  s.deleteSelection();
  expect(state().selection.items).toEqual([]);
  s.paste();
  expect(state().selection.items).toEqual(["Text"]);
});
