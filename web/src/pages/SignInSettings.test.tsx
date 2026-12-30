import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { SsoChoice, SsoSettings } from "../types";
import { SignIn } from "./SignIn";
import { SignInSettings } from "./SignInSettings";

const SETTINGS: SsoSettings = {
  callback: "https://reports.test/api/sso/callback",
  providers: [
    {
      enabled: false,
      client_id: "g-1",
      organization: { provider: "google", domains: ["example.com"] },
      secret_lost: false,
    },
  ],
  fixed: null,
};
let choices: SsoChoice[];
let sent: unknown[];

beforeEach(() => {
  sent = [];
  choices = [];
  // Not part of the test browser.
  HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) {
    this.open = true;
  };
  vi.stubGlobal("fetch", async (path: string, init: RequestInit) => {
    if (init.method === "PUT") {
      sent.push(JSON.parse(init.body as string));
      return new Response(null, { status: 204 });
    }
    return new Response(JSON.stringify(path === "/api/sso" ? choices : SETTINGS));
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const show = (page: React.ReactNode) =>
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter>{page}</MemoryRouter>
    </QueryClientProvider>,
  );

it("offers only the services that are turned on", async () => {
  choices = [
    { provider: "microsoft", name: "Microsoft" },
    { provider: "zoho", name: "Zoho" },
  ];
  show(<SignIn />);
  const link = await screen.findByRole("link", { name: "Sign in with Microsoft" });
  expect(link.getAttribute("href")).toMatch(/^\/api\/sso\/start\?provider=microsoft&to=/);
  expect(link.querySelector("svg.brand")).not.toBeNull();
  expect(screen.getByRole("link", { name: "Sign in with Zoho" })).toBeTruthy();
  expect(screen.queryByText(/Google/)).toBeNull();
});

it("offers only a password when nothing is turned on", async () => {
  show(<SignIn />);
  await waitFor(() => expect(screen.getByRole("button", { name: "Sign in" })).toBeTruthy());
  expect(screen.queryByText("or")).toBeNull();
  expect(screen.queryByRole("link")).toBeNull();
});

it("keeps the stored secret unless a new one is entered", async () => {
  show(<SignInSettings />);
  fireEvent.click(await screen.findByRole("button", { name: "Edit Google" }));
  const secret = screen.getByLabelText<HTMLInputElement>("Client secret");
  expect([secret.type, secret.value, secret.placeholder]).toEqual(["password", "", "Unchanged"]);
  fireEvent.change(screen.getByLabelText("Your domains"), { target: { value: "example.com, example.org" } });
  fireEvent.click(screen.getByRole("button", { name: "Save", hidden: true }));
  await waitFor(() => expect(sent).toHaveLength(1));
  const organization = { provider: "google", domains: ["example.com", "example.org"] };
  expect(sent[0]).toEqual({ enabled: false, client_id: "g-1", organization });
});

it("sets up a service for the first time", async () => {
  show(<SignInSettings />);
  fireEvent.click(await screen.findByRole("button", { name: "Set up Zoho" }));
  const type = (label: string, value: string) =>
    fireEvent.change(screen.getByLabelText(label), { target: { value } });
  type("Client ID", " 1000.X ");
  type("Client secret", "s3cret");
  type("Data center", "in");
  type("Your domains", "example.com");
  fireEvent.click(screen.getByRole("button", { name: "Save", hidden: true }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({
    enabled: true,
    client_id: "1000.X",
    client_secret: "s3cret",
    organization: { provider: "zoho", region: "in", domains: ["example.com"] },
  });
});
