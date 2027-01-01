import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { Schedule } from "../types";
import { ScheduleDialog } from "./ScheduleDialog";
import { Schedules } from "./Schedules";

const copies = { dataset: "people", address: "Email", params: { customer: "Customer" } };
const schedule: Schedule = {
  id: "s1",
  report_id: "r1",
  report: "Statement",
  owner: "Ada",
  mine: true,
  timing: { on: { every: "day" }, time: "07:00", time_zone: "UTC" },
  params: {},
  format: "pdf",
  recipients: [],
  copies,
  copies_sent: 1,
  copies_missed: 2,
  copies_waiting: 0,
  subject: "",
  message: "",
  enabled: true,
  next_run_at: "2027-01-02T07:00:00Z",
  last_run_at: "2027-01-01T07:00:00Z",
  last_status: "partial",
  last_error: "2 of 3 copies were not sent",
};

let sent: { method: string; path: string; body: unknown }[];
let schedules: Schedule[];
let problems: string[];

function answer(path: string, body: { copies?: { address: string } } | null) {
  const prompt = { type: "text", multi: false, required: false, default: null, options: null, needs: [] };
  switch (path) {
    case "/api/mail":
      return { available: true, domains: ["example.com"] };
    case "/api/schedules":
      return schedules;
    case "/api/reports/r1/prompts":
      return [
        { ...prompt, name: "customer", label: "Customer" },
        { ...prompt, name: "note", label: "Note" },
      ];
    case "/api/reports/r1/datasets":
      return ["orders", "people"];
    case "/api/reports/r1/copies": {
      const list = [
        { address: "n@example.com", params: { customer: "north" } },
        { address: "s@example.com", params: { customer: "south" } },
      ];
      return { columns: ["Name", "Email", "Customer"], copies: body?.copies?.address ? list : [], problems };
    }
    case "/api/schedules/s1/deliveries": {
      const row = { error: null, finished_at: null };
      return [
        { ...row, id: "d1", address: "n@example.com", params: { customer: "north" }, status: "sent" },
        { ...row, id: "d2", address: "s@example.com", params: { customer: "south" }, status: "unknown" },
        { ...row, id: "d3", address: "w@example.com", params: { customer: "west" }, status: "failed", error: "no" },
      ];
    }
    default:
      return null;
  }
}

beforeEach(() => {
  sent = [];
  problems = [];
  schedules = [schedule];
  // Not part of the test browser.
  HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) {
    this.open = true;
  };
  vi.stubGlobal("fetch", async (path: string, init: RequestInit) => {
    const method = init.method ?? "GET";
    const body = init.body ? JSON.parse(init.body as string) : null;
    if (method !== "GET") sent.push({ method, path, body });
    return new Response(JSON.stringify(answer(path, body)));
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function show(page: React.ReactNode) {
  const queries = new QueryClient();
  queries.setQueryData(["me"], { username: "ada", role: "designer", has_password: true });
  render(
    <QueryClientProvider client={queries}>
      <MemoryRouter>{page}</MemoryRouter>
    </QueryClientProvider>,
  );
}

const choose = (label: string, value: string) =>
  fireEvent.change(screen.getByLabelText(label), { target: { value } });
const press = (name: string) => fireEvent.click(screen.getByRole("button", { name, hidden: true }));
const last = () => sent[sent.length - 1];

it("plans a copy for each person, after a look and a test", async () => {
  const closed = vi.fn();
  show(<ScheduleDialog report={{ id: "r1", name: "Statement" }} onClose={closed} />);
  await screen.findByLabelText("Note");
  choose("What they get", "own");
  await screen.findByRole("option", { name: "people", hidden: true });
  choose("List of people", "people");
  // Columns that look right are chosen already.
  expect((await screen.findByLabelText<HTMLSelectElement>("Email address from")).value).toBe("Email");
  expect(screen.getByLabelText<HTMLSelectElement>("Customer from").value).toBe("Customer");
  // What comes from the list is not asked for as well.
  expect(screen.queryByLabelText("Customer")).toBeNull();
  choose("Note", "hello");

  press("Show who gets what");
  const table = await screen.findByRole("region", { name: "Who gets what", hidden: true });
  expect(within(table).getByText("south")).toBeTruthy();
  expect(last()?.body).toEqual({ params: { note: "hello" }, copies });
  choose("Try the copy for", "1");
  choose("Send it to yourself at", "me@example.com");
  fireEvent.keyDown(screen.getByLabelText("Send it to yourself at"), { key: "Enter" });
  await waitFor(() => expect(last()?.path).toBe("/api/reports/r1/copies/test"));
  expect(last()?.body).toMatchObject({ to: "me@example.com", copy: 1, copies, params: { note: "hello" } });

  // Other values have to be looked at again.
  choose("Note", "bye");
  expect(screen.queryByRole("region", { name: "Who gets what", hidden: true })).toBeNull();
  await waitFor(() => press("Save schedule"));
  await waitFor(() => expect(closed).toHaveBeenCalled());
  expect(last()).toMatchObject({ path: "/api/reports/r1/schedules", body: { copies, recipients: [] } });
});

it("shows what is wrong with the list, and sends no test then", async () => {
  problems = ["row 2, s@example.com: \"Customer\" is empty"];
  show(<ScheduleDialog report={{ id: "r1", name: "Statement" }} schedule={schedule} onClose={() => {}} />);
  await screen.findByLabelText("Customer from");
  press("Show who gets what");
  await screen.findByText(/row 2, s@example.com/);
  expect(screen.queryByLabelText("Send it to yourself at")).toBeNull();
});

it("goes back to the same file for everybody", async () => {
  show(<ScheduleDialog report={{ id: "r1", name: "Statement" }} schedule={schedule} onClose={() => {}} />);
  await screen.findByLabelText("Customer from");
  choose("What they get", "same");
  choose("Send to", "a@example.com");
  press("Save schedule");
  await waitFor(() => expect(last()?.method).toBe("PUT"));
  expect(last()?.body).toMatchObject({ copies: null, recipients: ["a@example.com"] });
});

it("shows who got theirs, and tries again", async () => {
  show(<Schedules />);
  await screen.findByText("1 of 3 copies sent");
  // Everybody would get it again, so this asks first.
  press("Send Statement now");
  expect(sent).toEqual([]);
  press("Cancel");
  press("Who got Statement");
  await screen.findByText("Not certain");
  press("Send the 1 that failed again");
  await waitFor(() => expect(sent).toEqual([{ method: "POST", path: "/api/schedules/s1/retry", body: null }]));
  await waitFor(() => press("Send the copy for s@example.com again"));
  await waitFor(() => expect(last()?.body).toBe("d2"));
  expect(screen.queryByRole("button", { name: "Send the copy for n@example.com again", hidden: true })).toBeNull();
});

it("can be stopped while it goes out", async () => {
  schedules = [{ ...schedule, last_status: "running", copies_waiting: 1 }];
  const original = answer;
  vi.stubGlobal("fetch", async (path: string, init: RequestInit) => {
    if (init.method === "POST") sent.push({ method: "POST", path, body: null });
    if (path !== "/api/schedules/s1/deliveries") return new Response(JSON.stringify(original(path, null)));
    const row = { id: "d1", address: "n@example.com", params: {}, status: "waiting", error: null, finished_at: null };
    return new Response(JSON.stringify([row]));
  });
  show(<Schedules />);
  await waitFor(() => press("Who got Statement"));
  await waitFor(() => press("Stop sending"));
  await waitFor(() => expect(sent[0]?.path).toBe("/api/schedules/s1/stop"));
});
