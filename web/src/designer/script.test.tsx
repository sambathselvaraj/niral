import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createMemoryRouter, RouterProvider } from "react-router";
import type { Report, User } from "../types";
import { DesignerPage } from "./DesignerPage";
import { lineFor, takeOver, turnBack } from "./designScript";
import { declaredNames, findItem, newItem, newKind, newReport } from "./model";
import * as s from "./store";

const state = () => s.useDesigner.getState();
const SCRIPT = `report.add_parameter(#{ name: "year", type: "integer" });
report.add_dataset(#{ name: "My rows", source: #{ type: "manual", columns: [#{ name: "city" }] } });
fn layout(report, params, data) {}`;

let asked: { path: string; body: Record<string, unknown> }[] = [];
let made: Report;

function serve(path: string, body: Record<string, unknown>): unknown {
  asked.push({ path, body });
  if (path === "/api/reports/1") return { definition: state().saved, folder_id: "f", version: 1, published_version: 1 };
  if (path === "/api/draft/script") return "// written";
  if (path === "/api/draft/prompts") return [{ name: "year" }];
  if (path === "/api/draft/design") return made;
  if (path.startsWith("/api/folders/")) return { files: [], datasets: [], reports: [] };
  return [];
}

beforeEach(() => {
  asked = [];
  const report = newReport("R");
  report.body.items.push(newItem(report, newKind("text")));
  made = { ...newReport("R"), script: "made" };
  s.open("1", report, { id: "1", folderId: "f", baseVersion: 1, publishedVersion: 1 });
  // The test browser reports a stopped animation as an error.
  vi.spyOn(Animation.prototype, "cancel").mockImplementation(() => {});
  vi.stubGlobal("fetch", async (path: string, init: RequestInit) => {
    const body = init.body ? (JSON.parse(init.body as string) as Record<string, unknown>) : {};
    return new Response(JSON.stringify(serve(path, body)));
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function show(user: Partial<User>) {
  const queries = new QueryClient();
  queries.setQueryData(["me"], { role: "designer", can_write_code: false, ...user });
  const router = createMemoryRouter([{ path: "/design/:id", element: <DesignerPage /> }], {
    initialEntries: ["/design/1"],
  });
  render(
    <QueryClientProvider client={queries}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
}

const view = (name: string) => fireEvent.click(screen.getByRole("radio", { name }));

it("reads names from a script, and from the report without one", () => {
  const report = newReport("R");
  expect(declaredNames(report)).toEqual({ parameters: [], datasets: [] });
  expect(declaredNames({ ...report, design: SCRIPT })).toEqual({ parameters: ["year"], datasets: ["My rows"] });
});

it("puts pieces where they can run", () => {
  const code = "report.page = #{};\n\n// Every run.\nfn layout(a, b, c) {\n    let x = 1;\n}\nfn b() {\n}";
  const page = "    report.body.add(#{});\n";
  expect([1, 4, 5, 6, 7].map((cursor) => lineFor(page, code, cursor))).toEqual([6, 6, 5, 6, 6]);
  expect([1, 5, 8].map((cursor) => lineFor("report.add_dataset(#{});\n", code, cursor))).toEqual([3, 3, 3]);
  expect(lineFor(page, "nothing yet", 1)).toBe(1);
});

it("goes to a script and back, one step each", async () => {
  takeOver(SCRIPT);
  expect(state().report.design).toBe(SCRIPT);
  // Only values the script still asks for are sent.
  s.useDesigner.setState({ values: { year: 2026, gone: 1 } });
  await turnBack();
  expect(asked.at(-1)?.body["params"]).toEqual({ year: 2026 });
  expect(state().report).toEqual(made);
  s.undo();
  expect(state().report.design).toBe(SCRIPT);
  s.undo();
  expect("design" in state().report).toBe(false);
  expect(findItem(state().report, "Text")).toBeTruthy();
});

it("takes over after asking, and locks the page", async () => {
  show({ can_write_code: true });
  view("Script");
  const start = await screen.findByRole("button", { name: "Edit as script" });
  await waitFor(() => expect(start.getAttribute("aria-disabled")).not.toBe("true"));
  fireEvent.click(start);
  expect(state().report.design).toBeUndefined();
  fireEvent.click(screen.getAllByRole("button", { name: "Edit as script" }).at(-1) as HTMLElement);
  await waitFor(() => expect(state().report.design).toBe("// written"));
  expect(await screen.findByRole("complementary", { name: "Insert into the script" })).toBeTruthy();
  view("Design");
  expect(screen.getByText("This report is made by a script")).toBeTruthy();
  expect(screen.queryByRole("main", { name: "Page" })).toBeNull();
});

it("keeps shortcuts of the page away from the script", async () => {
  show({ can_write_code: true });
  s.select({ items: ["Text"] });
  view("Script");
  const bar = await screen.findByRole("toolbar", { name: "Script" });
  fireEvent.keyDown(bar, { key: "Delete" });
  fireEvent.keyDown(bar, { key: "ArrowLeft" });
  expect(state().past).toEqual([]);
  view("Design");
  fireEvent.keyDown(screen.getByRole("toolbar", { name: "Editing" }), { key: "Delete" });
  expect(findItem(state().report, "Text")).toBeFalsy();
});

it("only shows the script to people who may not write code", async () => {
  s.open("1", { ...newReport("R"), design: SCRIPT }, { id: "1", folderId: "f", baseVersion: 1 });
  show({});
  const editor = await screen.findByRole("textbox", { name: "Script of the report" });
  expect(editor.getAttribute("aria-readonly")).toBe("true");
  expect(screen.queryByRole("complementary", { name: "Insert into the script" })).toBeNull();
  view("Design");
  expect(screen.getByRole("button", { name: "Open the script" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Turn back into drag and drop" })).toBeNull();
});
