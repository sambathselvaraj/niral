import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ApiKeys } from "./ApiKeys";

let sent: { method: string; path: string; body: unknown }[];

beforeEach(() => {
  sent = [];
  // Not part of the test browser.
  HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) {
    this.open = true;
  };
  vi.stubGlobal("fetch", async (path: string, init: RequestInit) => {
    const method = init.method ?? "GET";
    if (method !== "GET") sent.push({ method, path, body: init.body ? JSON.parse(init.body as string) : null });
    if (method === "DELETE") return new Response(null, { status: 204 });
    if (method === "POST") return new Response('"niral_run_secret"');
    if (path === "/api/folders") {
      return new Response(
        JSON.stringify([
          { id: "f2", parent_id: "f1", name: "2026", access: "view" },
          { id: "f1", parent_id: null, name: "Sales", access: "view" },
          { id: "f3", parent_id: "hidden", name: "Staff", access: "view" },
        ]),
      );
    }
    const key = { created_at: "2026-12-01T00:00:00Z", expires_at: "2027-03-01T00:00:00Z", last_used_at: null };
    return new Response(
      JSON.stringify([
        { ...key, id: "k1", name: "Shop", folders: ["Sales", "Staff"] },
        { ...key, id: "k2", name: "Archive", folders: null },
        { ...key, id: "k3", name: "Old", folders: [] },
      ]),
    );
  });
  const queries = new QueryClient();
  queries.setQueryData(["me"], { username: "ada", role: "viewer", has_password: true });
  render(
    <QueryClientProvider client={queries}>
      <MemoryRouter>
        <ApiKeys />
      </MemoryRouter>
    </QueryClientProvider>,
  );
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const type = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
const press = (name: string) => fireEvent.click(screen.getByRole("button", { name, hidden: true }));

it("says what each key can reach, and deletes one", async () => {
  await screen.findByText("Sales, Staff");
  expect(screen.getByText("All")).toBeTruthy();
  // Not the same as a key for everything.
  expect(screen.getByText("None that you can open")).toBeTruthy();
  press("Delete the key Shop");
  press("Delete key");
  await waitFor(() => expect(sent).toEqual([{ method: "DELETE", path: "/api/keys/k1", body: null }]));
});

it("makes a key for everything, and shows it once", async () => {
  press("New API key");
  type("Name", "Shop");
  press("Make the key");
  expect((await screen.findByLabelText<HTMLInputElement>("API key")).value).toBe("niral_run_secret");
  expect(screen.getByText(/can run every report that you can run/)).toBeTruthy();
  expect(sent[0]).toMatchObject({ path: "/api/keys", body: { name: "Shop", days: 90, folders: null } });
});

it("makes a key for some folders", async () => {
  press("New API key");
  type("Name", "Shop");
  type("Can run", "some");
  fireEvent.click(await screen.findByLabelText("Sales / 2026"));
  fireEvent.click(screen.getByLabelText("Sales"));
  fireEvent.click(screen.getByLabelText("Staff"));
  fireEvent.click(screen.getByLabelText("Sales"));
  press("Make the key");
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]?.body).toEqual({ name: "Shop", days: 90, folders: ["f2", "f3"] });
});
