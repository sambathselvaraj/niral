import { beforeEach, expect, test } from "vitest";
import { noted } from "./actions";
import { useDialog } from "./dialogs";
import { newItem, newKind, newReport } from "./model";
import { open, useDesigner } from "./store";

const report = newReport("R");
report.body.items.push(newItem(report, newKind("text")));
const name = report.body.items[0]?.name ?? "";
report.datasets.push({ name: "Sales", source: null, column_types: [], transform: null });

beforeEach(() => open("a", report, {}));

test("a note leads to what it is about", () => {
  noted(report, name)?.();
  expect(useDesigner.getState().selection.items).toEqual([name]);
  open("a", report, {});
  noted(report, `D4 (in ${name})`)?.();
  expect(useDesigner.getState().selection.items).toEqual([name]);
  noted(report, "Sales")?.();
  expect(useDialog.getState().request).toEqual({ open: "dataset", name: "Sales" });
  expect(noted(report, "Gone")).toBeNull();
  expect(noted(report, "D4 (in Gone)")).toBeNull();
});
