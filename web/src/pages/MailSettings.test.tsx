import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { MailServer, MailSettings as Settings } from "../types";
import { MailSettings } from "./MailSettings";

const NONE: Settings = { enabled: false, server: null, secret_lost: false, revision: "r1" };
const SERVER: MailServer = {
  host: "smtp.example.com",
  port: 587,
  security: "starttls",
  user: "reports@example.com",
  from: "Reports <reports@example.com>",
  domains: ["example.com"],
  max_mb: 15,
  microsoft: null,
};
const STORED: Settings = {
  enabled: true,
  server: SERVER,
  secret_lost: false,
  revision: "r2",
};
let settings: Settings;
let sent: unknown[];
let refusal: string | null;

beforeEach(() => {
  sent = [];
  refusal = null;
  // Not part of the test browser.
  HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) {
    this.open = true;
  };
  vi.stubGlobal("fetch", async (path: string, init: RequestInit) => {
    if (init.method !== "PUT") return new Response(JSON.stringify(settings));
    expect(path).toBe("/api/mail/settings");
    sent.push(JSON.parse(init.body as string));
    return refusal
      ? new Response(JSON.stringify({ error: refusal }), { status: 422 })
      : new Response(null, { status: 204 });
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

async function show(stored: Settings, label = "Server") {
  settings = stored;
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter>
        <MailSettings />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  await screen.findByLabelText(label);
}

const field = (label: string) => screen.getByLabelText<HTMLInputElement>(label);
const type = (label: string, value: string) => fireEvent.change(field(label), { target: { value } });
const press = (name: string) => fireEvent.click(screen.getByRole("button", { name, hidden: true }));

it("sets up a mail server", async () => {
  await show(NONE);
  expect(screen.queryByLabelText("Password")).toBeNull();
  type("Server", "smtp.example.com");
  type("Username", "reports@example.com");
  expect(field("Password").required).toBe(true);
  type("Password", "pa55");
  type("Sender", "Reports <reports@example.com>");
  expect(screen.getByText(/any address in the world/)).toBeTruthy();
  type("Allowed domains", "example.com, example.org");
  expect(screen.queryByText(/any address in the world/)).toBeNull();
  press("Save");
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({
    enabled: true,
    server: { ...STORED.server, domains: ["example.com", "example.org"] },
    password: "pa55",
    revision: "r1",
  });
});

it("keeps the stored password only for the same account", async () => {
  await show(STORED);
  expect([field("Password").placeholder, field("Password").required]).toEqual(["Unchanged", false]);
  press("Save");
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).not.toHaveProperty("password");
  type("Server", "smtp.elsewhere.org");
  expect(field("Password").required).toBe(true);
  screen.getByText(/Enter it again, because/);
});

it("asks for a password that was lost", async () => {
  await show({ ...STORED, secret_lost: true });
  expect(field("Password").required).toBe(true);
  screen.getByText(/cannot be read any more/);
});

it("does not sign in without encryption", async () => {
  await show(STORED);
  type("Encryption", "tls");
  expect(field("Port").value).toBe("465");
  type("Port", "2525");
  type("Encryption", "none");
  expect(field("Port").value).toBe("2525");
  expect(screen.queryByLabelText("Username")).toBeNull();
  press("Save");
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toMatchObject({ server: { security: "none", port: 2525, user: null } });
  expect(sent[0]).not.toHaveProperty("password");
});

it("shows why the mail server was refused, and keeps what was typed", async () => {
  refusal = "the mail server does not work with these settings";
  await show(STORED);
  type("Sender", "Other <other@example.com>");
  press("Save");
  expect((await screen.findByRole("alert")).textContent).toBe("The mail server does not work with these settings.");
  expect(field("Sender").value).toBe("Other <other@example.com>");
});

it("removes the mail server after asking", async () => {
  await show(STORED);
  press("Remove the mail server");
  expect(sent).toHaveLength(0);
  press("Remove");
  await waitFor(() => expect(sent).toEqual([{ enabled: false, server: null, revision: "r2" }]));
});

const ID = "6731de76-14a6-49ae-97bc-6eba6914391e";
const APP = "11111111-2222-4333-8444-555555555555";

it("signs in at Microsoft 365 as an app", async () => {
  const before = { ...SERVER, host: "smtp.office365.com" };
  await show({ ...STORED, server: before });
  screen.getByText(/Microsoft stops taking passwords/);
  type("Send through", "microsoft");
  expect(screen.queryByLabelText("Server")).toBeNull();
  expect(screen.queryByText(/Microsoft stops taking passwords/)).toBeNull();
  expect(field("Mailbox").value).toBe("reports@example.com");
  // The stored password is not the secret of the app.
  expect(field("Client secret").required).toBe(true);
  type("Tenant ID", ID);
  type("Application ID", APP);
  type("Client secret", "s3cret");
  press("Save");
  await waitFor(() => expect(sent).toHaveLength(1));
  const microsoft = { tenant: ID, client_id: APP };
  expect(sent[0]).toEqual({ enabled: true, server: { ...before, microsoft }, password: "s3cret", revision: "r2" });
});

it("keeps the secret for another mailbox, but not for another app", async () => {
  await show({ ...STORED, server: { ...SERVER, microsoft: { tenant: ID, client_id: APP } } }, "Mailbox");
  type("Mailbox", "other@example.com");
  type("Tenant ID", ` ${ID.toUpperCase()} `);
  expect(field("Client secret").required).toBe(false);
  type("Application ID", ID);
  expect(field("Client secret").required).toBe(true);
  screen.getByText(/because the tenant or application changed/);
});
