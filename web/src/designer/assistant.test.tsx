import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { AiEvent, AiInfo, Report } from "../types";
import { steps, useAssistant } from "./assistant";
import { DesignerPage } from "./DesignerPage";
import { newItem, newKind, newReport } from "./model";
import * as s from "./store";

const state = () => s.useDesigner.getState();
const ON: AiInfo = { mcp: null, assistant: { provider: "Anthropic", model: "claude-opus-5-6", rows: false } };

let info: AiInfo;
let asked: Record<string, unknown>[];
let previewed: unknown[];
/** Sends the browser a part of the answer. */
let send: (text: string) => void;
let end: () => void;
let first: Report;

const line = (event: AiEvent) => `${JSON.stringify(event)}\n`;
const changed = (name: string): Report => ({ ...first, name });

beforeEach(() => {
  info = ON;
  asked = [];
  previewed = [];
  first = newReport("R");
  first.body.items.push(newItem(first, newKind("text")));
  s.open("1", first, { id: "1", folderId: "f", baseVersion: 3, publishedVersion: 1 });
  // The test browser reports a stopped animation as an error.
  vi.spyOn(Animation.prototype, "cancel").mockImplementation(() => {});
  vi.stubGlobal("fetch", async (path: string, init: RequestInit) => {
    if (path === "/api/ai") return new Response(JSON.stringify(info));
    if (path === "/api/ai/chat") {
      asked.push(JSON.parse(init.body as string) as Record<string, unknown>);
      const body = new ReadableStream<Uint8Array>({
        start(controller) {
          send = (text) => controller.enqueue(new TextEncoder().encode(text));
          end = () => controller.close();
          init.signal?.addEventListener("abort", () => controller.error(new DOMException("", "AbortError")));
        },
      });
      return new Response(body);
    }
    if (path === "/api/draft/prompts") previewed.push(JSON.parse(init.body as string));
    return new Response("[]");
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function show() {
  const queries = new QueryClient();
  queries.setQueryData(["me"], { role: "designer", can_write_code: true });
  const router = createMemoryRouter([{ path: "/design/:id", element: <DesignerPage /> }], {
    initialEntries: ["/design/1"],
  });
  render(
    <QueryClientProvider client={queries}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
}

const button = (name: string) => screen.getByRole("button", { name });
const off = (name: string) => button(name).getAttribute("aria-disabled") === "true";
const box = () => screen.getByLabelText<HTMLTextAreaElement>("Message to the assistant");

async function say(text: string) {
  const before = asked.length;
  fireEvent.change(box(), { target: { value: text } });
  fireEvent.keyDown(box(), { key: "Enter" });
  await waitFor(() => expect(asked).toHaveLength(before + 1));
}

async function openPanel() {
  show();
  fireEvent.click(await screen.findByRole("button", { name: "Assistant" }));
}

it("is only offered when an administrator turned it on", async () => {
  info = { mcp: null, assistant: null };
  show();
  await screen.findByRole("button", { name: "Save" });
  expect(screen.queryByRole("button", { name: "Assistant" })).toBeNull();
});

it("changes the report as one step, and goes back to the saved version", async () => {
  await openPanel();
  expect(screen.getByText(/are sent to Anthropic/)).toBeTruthy();
  expect(off("Revert to last saved version")).toBe(true);
  await say("Add totals");
  expect(asked[0]).toMatchObject({ chat: null, report_id: "1", folder_id: "f", text: "Add totals" });

  // Characters and lines arrive in any pieces, and empty lines in between.
  const said = line({ event: "started", chat: "c1", fresh: true }) + line({ event: "text", text: "Größe is next." });
  send(said.slice(0, 20));
  send(`${said.slice(20)}\n\n`);
  // New words fade in, in pieces of their own.
  await waitFor(() => expect(screen.getByRole("log").textContent).toContain("Größe is next."));
  expect(document.querySelector(".designer-view")?.hasAttribute("inert")).toBe(true);
  expect(off("Save")).toBe(true);
  send(line({ event: "tool", name: "edit_report" }) + line({ event: "report", report: changed("A") }));
  send(line({ event: "tool", name: "edit_report" }) + line({ event: "report", report: changed("B") }));
  send(line({ event: "done" }));
  end();
  await waitFor(() => expect(state().report.name).toBe("B"));
  await waitFor(() => expect(off("Save")).toBe(false));
  expect(screen.getByText("Changed the report, 2 times")).toBeTruthy();
  expect(state().past).toEqual([first]);

  fireEvent.click(button("Revert to last saved version"));
  expect(state().report).toBe(first);
  expect(s.isDirty(state())).toBe(false);
  s.undo();
  expect(state().report.name).toBe("B");

  // It is told what the report looks like now.
  await say("And a chart");
  expect(asked[1]).toMatchObject({ chat: "c1", definition: { name: "B" } });
  send(line({ event: "started", chat: "c2", fresh: true }) + line({ event: "done" }));
  end();
  await screen.findByText("The assistant no longer remembers what was said before this.");
});

it("runs the preview again after each change from the panel", async () => {
  await openPanel();
  fireEvent.click(screen.getByRole("radio", { name: "Preview" }));
  const latest = () => (previewed.at(-1) as { definition: Report } | undefined)?.definition.name;
  await waitFor(() => expect(latest()).toBe("R"));
  await say("Go");
  send(line({ event: "report", report: changed("A") }) + line({ event: "done" }));
  end();
  await waitFor(() => expect(latest()).toBe("A"));
  await waitFor(() => expect(off("Revert to last saved version")).toBe(false));
  fireEvent.click(button("Revert to last saved version"));
  await waitFor(() => expect(latest()).toBe("R"));
  fireEvent.click(button("Undo"));
  await waitFor(() => expect(latest()).toBe("A"));
});

it("keeps what was changed when it is stopped or fails", async () => {
  await openPanel();
  await say("Go");
  send(line({ event: "started", chat: "c", fresh: true }) + line({ event: "report", report: changed("A") }));
  await waitFor(() => expect(state().report.name).toBe("A"));
  fireEvent.click(button("Stop"));
  await screen.findByText("Stopped.");
  expect(state().report.name).toBe("A");
  await say("Again");
  send(line({ event: "failed", why: "the provider is busy" }));
  end();
  await screen.findByText("The provider is busy.");
  await say("Once more");
  end();
  await screen.findByText(/The connection was lost/);
});

it("does not send while a word is being composed", async () => {
  await openPanel();
  fireEvent.change(box(), { target: { value: "売上" } });
  fireEvent.keyDown(box(), { key: "Enter", isComposing: true });
  fireEvent.keyDown(box(), { key: "Enter", keyCode: 229 });
  fireEvent.keyDown(box(), { key: "Enter", shiftKey: true });
  expect(asked).toHaveLength(0);
  expect(useAssistant.getState().said).toHaveLength(0);
});

it("cannot go back before the first save", async () => {
  await openPanel();
  s.useDesigner.setState({ saved: null });
  await waitFor(() => expect(off("Revert to last saved version")).toBe(true));
});

it("tells steps in plain words", () => {
  expect(steps(["list_tables", "describe_table", "describe_table", "new_one"])).toEqual([
    "Looked for tables",
    "Looked at a table, 2 times",
    "new_one",
  ]);
});
