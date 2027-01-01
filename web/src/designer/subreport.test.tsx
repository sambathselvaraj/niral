import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { AsSubreport } from "../types";
import { addComponent } from "./actions";
import { findItem, newReport, placeItem, type SubreportKind } from "./model";
import { Properties } from "./Properties";
import * as s from "./store";

const ORDER = "11111111-1111-4111-8111-111111111111";
const state = () => s.useDesigner.getState();
const sub = () => findItem(state().report, "Subreport")?.item as unknown as SubreportKind;

let inner: AsSubreport | null;

beforeEach(() => {
  inner = {
    name: "One order",
    folder_id: "g",
    parameters: [
      { name: "Id", label: "Order", type: "integer", multi: false, needed: true, hidden: false },
      { name: "who", label: "who", type: "text", multi: false, needed: false, hidden: true },
    ],
  };
  s.open("1", newReport("R"), { id: "1", folderId: "f", baseVersion: 1, publishedVersion: 1 });
  vi.stubGlobal("fetch", async (path: string) => {
    const answer = () => {
      if (path.endsWith("/as-subreport")) return inner;
      if (path === "/api/folders") return [{ id: "f", name: "Here" }, { id: "g", name: "Orders" }]; // prettier-ignore
      const report = { id: ORDER, name: "One order", latest_version: 1, published_version: 1, updated_at: "" };
      const draft = { ...report, id: "2", name: "Not ready", published_version: null };
      return { files: [], datasets: [], reports: [report, draft] };
    };
    const found = answer();
    return new Response(JSON.stringify(found ?? { error: "not found" }), { status: found ? 200 : 404 });
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const show = () =>
  render(
    <QueryClientProvider client={new QueryClient()}>
      <Properties />
    </QueryClientProvider>,
  );

const type = (label: string, value: string) => {
  const input = screen.getByLabelText(label);
  fireEvent.change(input, { target: { value } });
  fireEvent.blur(input);
};

it("chooses a report and gives it values", async () => {
  addComponent("subreport");
  show();
  await screen.findByRole("option", { name: "One order" });
  expect(screen.queryByRole("option", { name: "Not ready" })).toBeNull();
  fireEvent.change(screen.getByLabelText("Report"), { target: { value: ORDER } });
  expect(sub().report).toBe(ORDER);

  await screen.findByRole("group", { name: "Values for its parameters" });
  expect(screen.getByLabelText<HTMLInputElement>("Order").placeholder).toBe("Needed");
  expect(screen.getByLabelText<HTMLInputElement>("who (hidden)").placeholder).toBe("Its own value");
  type("Order", "=fields.id");
  expect(sub().parameters).toEqual({ Id: "=fields.id" });
  // Without a value it is not passed at all.
  type("Order", "");
  expect(sub().parameters).toEqual({});
});

it("keeps what an imported report passes on", async () => {
  addComponent("subreport");
  s.editItem("Subreport", (k) => Object.assign(k, { report: ORDER, parameters: { ID: "=1", Gone: "2" } }));
  show();
  expect(((await screen.findByLabelText("Order")) as HTMLInputElement).value).toBe("=1");
  fireEvent.click(screen.getByRole("button", { name: "Remove Gone" }));
  expect(sub().parameters).toEqual({ ID: "=1" });
});

it("explains a report that cannot be opened", async () => {
  inner = null;
  addComponent("subreport");
  s.editItem("Subreport", (k) => Object.assign(k, { report: ORDER, parameters: { Id: "3" } }));
  show();
  await screen.findByText(/not published, or you have no access/);
  expect(screen.getByLabelText<HTMLInputElement>("Id").value).toBe("3");
});

it("stays out of page headers", () => {
  addComponent("subreport", { container: "page_header", x: 0, y: 0 });
  expect(state().report.body.items).toHaveLength(1);
  s.edit((draft) => placeItem(draft, "Subreport", "page_footer", 0, 0));
  expect(state().report.page_footer.items).toHaveLength(0);
});
