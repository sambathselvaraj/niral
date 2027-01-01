import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { Prompt } from "../types";
import type { LoadPrompts, Values } from "./ParamForm";
import { Runner } from "./Runner";

vi.mock("pdfjs-dist", () => ({
  GlobalWorkerOptions: {},
  getDocument: () => ({
    promise: Promise.resolve({
      numPages: 2,
      getPage: () => Promise.resolve({ getViewport: () => ({ width: 100, height: 100 }) }),
    }),
    destroy: () => Promise.resolve(),
  }),
}));

const YEAR: Prompt = {
  name: "year",
  label: "Year",
  type: "integer",
  multi: false,
  required: true,
  default: 2026,
  options: null,
  needs: [],
  hidden: false,
};
let outlineWorks: boolean;
let sent: RequestInit[];

beforeEach(() => {
  outlineWorks = true;
  sent = [];
  vi.stubGlobal("fetch", async (path: string, init: RequestInit) => {
    if (path === "/api/outline") sent.push(init);
    if (path === "/api/outline")
      return new Response(outlineWorks ? "%PDF" : "{}", { status: outlineWorks ? 200 : 422 });
    return new Response(JSON.stringify({ id: "1", status: "done", warnings: [], problems: [] }));
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function show(prompts: Prompt[], body?: unknown, load: LoadPrompts = () => Promise.resolve(prompts)) {
  const begin = vi.fn<(values: Values, format: string) => Promise<string>>(() => Promise.resolve("1"));
  render(
    <QueryClientProvider client={new QueryClient()}>
      <Runner
        name="Sales"
        promptsKey={["r"]}
        loadPrompts={load}
        begin={begin}
        outline={{ path: "/outline", body }}
      />
    </QueryClientProvider>,
  );
  return begin;
}

it("shows the layout until the report is run", async () => {
  const begin = show([YEAR]);
  await screen.findByRole("region", { name: "Layout of Sales, with placeholders" });
  await screen.findByText("Page 1 of 2");
  screen.getByText("Layout only.");
  // There is nothing worth saving yet.
  expect(screen.queryByRole("link", { name: "PDF" })).toBeNull();
  expect(begin).not.toHaveBeenCalled();

  fireEvent.click(screen.getByRole("button", { name: /run/i }));
  await screen.findByRole("region", { name: "Pages of Sales" });
  expect(screen.queryByText("Layout only.")).toBeNull();
  screen.getByRole("link", { name: "PDF" });
});

it("gets the layout of a report that is not saved", async () => {
  show([YEAR], { definition: "draft" });
  await screen.findByText("Page 1 of 2");
  expect(sent).toHaveLength(1);
  expect(sent[0]).toMatchObject({ method: "POST", body: '{"definition":"draft"}' });
});

it("still asks for the values when there is no layout to show", async () => {
  outlineWorks = false;
  show([YEAR]);
  await screen.findByText("Fill in the values and run the report.");
  expect(screen.queryByText("Layout only.")).toBeNull();
});

it("runs straight away without questions", async () => {
  const begin = show([]);
  await screen.findByRole("region", { name: "Pages of Sales" });
  expect(begin).toHaveBeenCalledOnce();
});

const COUNTRY: Prompt = { ...YEAR, name: "country", label: "Country", type: "text", default: null };
const cities = (labels: string[]): Prompt[] => [
  {
    ...COUNTRY,
    options: [
      { value: "FR", label: "France" },
      { value: "IT", label: "Italy" },
    ],
  },
  {
    ...COUNTRY,
    name: "city",
    label: "City",
    default: labels[0] ?? null,
    needs: ["country"],
    options: labels.map((value) => ({ value, label: value })),
  },
];

it("offers the choices that go with what was chosen before", async () => {
  const known: Record<string, string[]> = { FR: ["Lyon", "Paris"], IT: ["Rome"] };
  const load = vi.fn((entered: Values) => Promise.resolve(cities(known[String(entered.country)] ?? [])));
  const begin = show([], undefined, load);
  const country = await screen.findByLabelText<HTMLSelectElement>("Country");
  const city = screen.getByLabelText<HTMLSelectElement>("City");
  const chosen = () => city.options[city.selectedIndex]?.textContent;
  screen.getByText("The choices depend on Country.");

  fireEvent.change(country, { target: { value: "0" } });
  await screen.findByRole("option", { name: "Paris" });
  expect(chosen()).toBe("Lyon");
  expect(screen.queryByText("The choices depend on Country.")).toBeNull();
  fireEvent.change(city, { target: { value: "1" } });
  expect(chosen()).toBe("Paris");

  // Paris is not in Italy, and nobody has to notice that by themselves.
  fireEvent.change(country, { target: { value: "1" } });
  await screen.findByRole("option", { name: "Rome" });
  expect(chosen()).toBe("Rome");
  // Only the country has others that depend on it.
  expect(load).toHaveBeenCalledTimes(3);
  fireEvent.click(screen.getByRole("button", { name: /run/i }));
  await screen.findByRole("region", { name: "Pages of Sales" });
  expect(begin).toHaveBeenCalledWith({ country: "IT", city: "Rome" }, "pdf");
});

it("does not ask for what is hidden", async () => {
  const begin = show([{ ...YEAR, hidden: true }]);
  await screen.findByRole("region", { name: "Pages of Sales" });
  expect(screen.queryByLabelText("Year")).toBeNull();
  expect(begin).toHaveBeenCalledWith({}, "pdf");
});
