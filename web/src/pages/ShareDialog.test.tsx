import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { Guest } from "../types";
import { ShareDialog } from "./ShareDialog";

const GUESTS: Guest[] = [
  { kind: "group", id: "g", name: "North", username: null, viewer: false, access: "view", inherited: null },
  { kind: "user", id: "a", name: "Asha", username: "asha.r", viewer: false, access: null, inherited: "edit" },
  { kind: "user", id: "v", name: "Vik", username: "vik", viewer: true, access: "manage", inherited: null },
];
let sent: unknown[];

beforeEach(() => {
  sent = [];
  // Not part of the test browser.
  HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) {
    this.open = true;
  };
  vi.stubGlobal("fetch", async (_: string, init: RequestInit) => {
    if (init.method !== "POST") return new Response(JSON.stringify(GUESTS));
    sent.push(JSON.parse(init.body as string));
    return new Response(null, { status: 204 });
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

it("invites groups and people, and sends only what was changed", async () => {
  const onClose = vi.fn();
  render(
    <QueryClientProvider client={new QueryClient()}>
      <ShareDialog folder={{ id: "f", parent_id: null, name: "Sales", access: "manage" }} onClose={onClose} />
    </QueryClientProvider>,
  );
  const north = await screen.findByLabelText<HTMLSelectElement>("North");
  expect(north.value).toBe("view");
  const asha = screen.getByLabelText<HTMLSelectElement>(/^Asha asha\.r From a folder above: can design reports/);
  expect(asha.value).toBe("");
  // Viewers can only run reports, also when more was given.
  const vik = screen.getByLabelText<HTMLSelectElement>(/^Vik/);
  expect(vik.value).toBe("view");
  expect(within(vik).getAllByRole("option", { hidden: true })).toHaveLength(2);

  fireEvent.change(north, { target: { value: "" } });
  fireEvent.change(asha, { target: { value: "manage" } });
  fireEvent.click(screen.getByRole("button", { name: "Save", hidden: true }));
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(sent).toEqual([
    [
      { kind: "group", id: "g", access: null },
      { kind: "user", id: "a", access: "manage" },
    ],
  ]);
});
