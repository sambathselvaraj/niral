import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { AiSettings as Settings } from "../types";
import { AiSettings } from "./AiSettings";
import { AiTools } from "./AiTools";
import { Authorize } from "./Authorize";

const OFF: Settings = {
  mcp_enabled: false,
  mcp_rows: false,
  address: "https://reports.test/mcp",
  assistant_enabled: false,
  assistant_rows: false,
  provider: null,
  secret_lost: false,
  claude_code: false,
  revision: "r1",
};
let settings: Settings;
let mcp: string | null;
let sent: { method: string; path: string; body: unknown }[];

beforeEach(() => {
  sent = [];
  settings = OFF;
  mcp = "https://reports.test/mcp";
  // Not part of the test browser.
  HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) {
    this.open = true;
  };
  vi.stubGlobal("fetch", async (path: string, init: RequestInit) => {
    const method = init.method ?? "GET";
    if (method !== "GET") sent.push({ method, path, body: init.body ? JSON.parse(init.body as string) : null });
    if (method === "PUT" || method === "DELETE") return new Response(null, { status: 204 });
    if (path === "/api/ai/keys") return new Response('"niral_secret"');
    if (path === "/api/ai/request") return new Response('"http://127.0.0.1:9/callback?code=c"');
    if (path.startsWith("/api/ai/request?")) {
      return new Response(JSON.stringify({ tool: "Claude Code", host: "127.0.0.1:9", local: true, days: 90 }));
    }
    if (path === "/api/ai/access") {
      const access = { id: "a1", name: "Laptop", is_key: true, created_at: "2026-12-01T00:00:00Z" };
      return new Response(JSON.stringify([{ ...access, expires_at: "2027-03-01T00:00:00Z", last_used_at: null }]));
    }
    return new Response(JSON.stringify(path === "/api/ai" ? { mcp, assistant: null } : settings));
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function show(page: React.ReactNode, address = "/") {
  const queries = new QueryClient();
  queries.setQueryData(["me"], { username: "ada", role: "admin" });
  render(
    <QueryClientProvider client={queries}>
      <MemoryRouter initialEntries={[address]}>{page}</MemoryRouter>
    </QueryClientProvider>,
  );
}

const type = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
const press = (name: string) => fireEvent.click(screen.getByRole("button", { name, hidden: true }));

it("turns on AI tools without asking for a provider", async () => {
  show(<AiSettings />);
  fireEvent.click(await screen.findByLabelText("Let AI tools connect"));
  expect(screen.queryByLabelText("Provider")).toBeNull();
  press("Save");
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]?.body).toEqual({
    mcp_enabled: true,
    mcp_rows: false,
    assistant_enabled: false,
    assistant_rows: false,
    provider: null,
    revision: "r1",
  });
});

it("sets up the assistant with an AWS access key", async () => {
  show(<AiSettings />);
  fireEvent.click(await screen.findByLabelText("Offer the assistant"));
  expect(screen.getByLabelText<HTMLInputElement>("Model").value).toBe("claude-opus-5-6");
  type("Provider", "bedrock");
  type("AWS region", "eu-central-1");
  type("Sign in with", "server");
  expect(screen.queryByLabelText("API key")).toBeNull();
  type("Sign in with", "access_key");
  type("Access key ID", "AKIA1");
  type("Secret access key", "s3cret");
  press("Save");
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]?.body).toMatchObject({
    assistant_enabled: true,
    provider: {
      provider: "bedrock",
      model: "global.anthropic.claude-opus-5-6",
      region: "eu-central-1",
      sign_in: { how: "access_key", id: "AKIA1" },
    },
    secret: "s3cret",
  });
});

it("keeps the stored key unless another provider is chosen", async () => {
  settings = { ...OFF, assistant_enabled: true, provider: { provider: "open_ai", model: "gpt-6-luna" } };
  show(<AiSettings />);
  const key = await screen.findByLabelText<HTMLInputElement>("API key");
  expect([key.placeholder, key.required]).toEqual(["Unchanged", false]);
  press("Save");
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]?.body).not.toHaveProperty("secret");
  await waitFor(() =>
    expect(screen.getByRole("button", { name: "Save" }).getAttribute("aria-disabled")).not.toBe("true"),
  );
  press("Turn off the assistant and delete its key");
  await waitFor(() => expect(sent).toHaveLength(2));
  expect(sent[1]?.body).toMatchObject({ assistant_enabled: false, provider: null, revision: "r1" });
  type("Provider", "gemini");
  expect(screen.getByLabelText<HTMLInputElement>("API key").required).toBe(true);
});

it("offers Claude Code only where the server has it", async () => {
  show(<AiSettings />);
  fireEvent.click(await screen.findByLabelText("Offer the assistant"));
  expect(screen.queryByRole("option", { name: "Claude Code on this server" })).toBeNull();
  cleanup();
  settings = { ...OFF, claude_code: true };
  show(<AiSettings />);
  fireEvent.click(await screen.findByLabelText("Offer the assistant"));
  type("Provider", "claude_code");
  expect(screen.queryByLabelText("API key")).toBeNull();
  press("Save");
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]?.body).toMatchObject({ provider: { provider: "claude_code", model: "opus" } });
});

it("shows how to connect, and a new key once", async () => {
  show(<AiTools />);
  await screen.findByText(/claude mcp login niral/);
  type("Tool", "codex");
  expect(screen.getByText(/codex mcp add niral --url https:\/\/reports.test\/mcp$/)).toBeTruthy();
  press("New API key");
  expect(screen.getByText(/pauses when you have not signed in/)).toBeTruthy();
  type("Name", " Laptop ");
  press("Make the key");
  expect((await screen.findByLabelText<HTMLInputElement>("API key")).value).toBe("niral_secret");
  expect(sent[0]?.body).toEqual({ name: "Laptop", days: 90 });
  press("Done");
  press("End the access of Laptop");
  press("End access");
  await waitFor(() => expect(sent[1]).toMatchObject({ method: "DELETE", path: "/api/ai/access/a1" }));
});

it("says when AI tools are off", async () => {
  mcp = null;
  show(<AiTools />);
  await screen.findByText("AI tools cannot connect");
});

it("asks before a tool gets access", async () => {
  const went = vi.spyOn(location, "assign").mockImplementation(() => {});
  show(<Authorize />, "/oauth/authorize?client_id=x&state=a%2Bb");
  await screen.findByText("Let “Claude Code” work on reports for you?");
  expect(screen.getByText("ada")).toBeTruthy();
  expect(sent).toHaveLength(0);
  press("Connect");
  await waitFor(() => expect(went).toHaveBeenCalledWith("http://127.0.0.1:9/callback?code=c"));
  expect(sent[0]?.body).toEqual({ client_id: "x", state: "a+b", agreed: true });
});
