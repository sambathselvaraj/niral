import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { visitWith } from "../api";
import type { Embedded } from "../types";
import { Embed } from "./Embed";

vi.mock("pdfjs-dist", () => ({
  GlobalWorkerOptions: {},
  getDocument: () => ({
    promise: Promise.resolve({
      numPages: 1,
      getPage: () => Promise.resolve({ getViewport: () => ({ width: 100, height: 100 }) }),
    }),
    destroy: () => Promise.resolve(),
  }),
}));

const REPORT: Embedded = { name: "Orders", prompts: [] };
let asked: [path: string, init: RequestInit][];
let status: number;

beforeEach(() => {
  asked = [];
  status = 200;
  visitWith("s3cret");
  vi.stubGlobal("fetch", async (path: string, init: RequestInit) => {
    asked.push([path, init]);
    if (status !== 200) return new Response(JSON.stringify({ error: "sign in first" }), { status });
    if (path === "/api/embed") return new Response(JSON.stringify(REPORT));
    if (path === "/api/embed/runs") return new Response(JSON.stringify("7"));
    if (path.endsWith("/file")) return new Response("%PDF");
    return new Response(JSON.stringify({ id: "7", status: "done", format: "pdf", warnings: [], problems: [] }));
  });
});

afterEach(() => {
  cleanup();
  visitWith(null);
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function show() {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <Embed />
    </QueryClientProvider>,
  );
}

it("shows the report with nothing but the secret of the link", async () => {
  show();
  await screen.findByRole("region", { name: "Pages of Orders" });
  await screen.findByText("Page 1 of 1");
  expect(document.title).toBe("Orders");
  expect(new Set(asked.map(([path]) => path))).toEqual(
    new Set(["/api/embed", "/api/embed/runs", "/api/embed/runs/7", "/api/embed/runs/7/file"]),
  );
  for (const [, init] of asked) {
    expect(init.credentials).toBe("omit");
    expect(init.headers).toMatchObject({ Authorization: "Bearer s3cret" });
  }

  // A plain link would not have the secret.
  expect(screen.queryByRole("link", { name: "PDF" })).toBeNull();
  const saved: string[] = [];
  vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
    saved.push(`${this.download} ${this.href.slice(0, 5)}`);
  });
  fireEvent.click(screen.getByRole("button", { name: "PDF" }));
  await waitFor(() => expect(saved).toEqual(["Orders.pdf blob:"]));
});

it("says when the link has ended", async () => {
  status = 401;
  show();
  await screen.findByText("Load the page again to see it.");
});
