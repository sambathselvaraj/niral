import { describe, expect, it } from "vitest";
import type { Report, SampleColumn } from "../types";
import * as c from "./chart";
import * as m from "./model";

const field = (name: string, type: SampleColumn["type"] = "text") => ({ name, type });
const choices: c.ChartChoices = {
  form: "column",
  dataset: "Sales",
  category: field("region"),
  period: "month",
  aggregate: "sum",
  value: field("Net amount", "decimal"),
  split: null,
};
const chart = (changes: Partial<c.ChartChoices> = {}) => c.newChart({ ...choices, ...changes });

function report(): Report {
  const report = m.newReport("R");
  report.datasets.push({ name: "Sales", source: null, column_types: [], transform: null });
  return report;
}

describe("a new chart", () => {
  it("adds values up rather than taking one row", () => {
    expect(chart().values).toEqual([{ value: 'sum(fields["Net amount"])', label: "Net amount" }]);
    expect(chart({ aggregate: "count" }).values[0]?.value).toBe("count()");
    expect(chart({ value: undefined }).title).toBe("Count by region");
  });

  it("puts dates in order and names by size", () => {
    const months = chart({ category: field("sold", "date") });
    expect(months.category).toBe("start_of_month(fields.sold)");
    expect(c.orderOf(months)).toBe("name");
    expect(c.orderOf(chart({ form: "pie" }))).toBe("largest");
    expect(c.orderOf(chart())).toBe("data");
  });

  it("never splits a pie", () => {
    expect(chart({ split: "channel" }).series).toBe("fields.channel");
    expect(chart({ split: "channel", form: "pie" }).series).toBeNull();
    const split = chart({ split: "channel" });
    c.setForm(split, "pie");
    expect(split.series).toBeNull();
  });
});

it("what the largest are compared by follows the value", () => {
  const bars = chart();
  bars.top = { by: bars.values[0]?.value ?? "", count: 5, percent: false, smallest: false };
  c.keepOrder(bars, (d) => d.values[0] && (d.values[0].value = "count()"));
  expect(bars.top.by).toBe("count()");
  bars.top.by = "max(fields.sold)";
  c.keepOrder(bars, (d) => d.values[0] && (d.values[0].value = "sum(fields.n)"));
  expect(bars.top.by).toBe("max(fields.sold)");
});

it("the order follows a changed value or category", () => {
  const pie = chart({ form: "pie" });
  c.keepOrder(pie, (d) => d.values[0] && (d.values[0].value = "count()"));
  expect(pie.sort).toEqual([{ by: "count()", descending: true }]);
  pie.sort = [{ by: "fields.rank", descending: false }];
  c.keepOrder(pie, (d) => (d.category = "fields.name"));
  expect(pie.sort[0]?.by).toBe("fields.rank");
});

describe("placing charts", () => {
  it("fits the page width", () => {
    const r = report();
    c.addChart(r, chart(), { container: "body", x: m.mm(100), y: 0 });
    expect(r.body.items[0]?.width).toBe(m.mm(80));
  });

  it("is refused in page headers and footers, however it gets there", () => {
    const r = report();
    expect(c.addChart(r, chart(), { container: "page_header", x: 0, y: 0 })).toBeNull();
    c.addChart(r, chart(), { container: "body", x: 0, y: 0 });
    m.placeItem(r, "Chart", "page_footer", 0, 0);
    expect(r.body.items).toHaveLength(1);
    const frame = m.newItem(r, m.newKind("rectangle"));
    r.body.items.push(frame);
    m.placeItem(r, "Chart", `item:${frame.name}`, 0, 0);
    expect(r.body.items).toHaveLength(1);
    expect(m.insertCopies(r, [frame], "page_header", 0)).toEqual([]);
    m.placeItem(r, frame.name, "page_header", 0, 0);
    expect(r.page_header.items).toEqual([]);
  });

  it("gets a rectangle and room in an empty cell", () => {
    const r = report();
    const table = m.newTable(r, { dataset: "Sales", columns: [field("a")], groupBy: null, totals: false }, m.mm(100));
    r.body.items.push(m.newItem(r, table));
    const cell = { table: "Table", part: "body", row: 1, column: 0 } as const;
    expect(c.addChart(r, chart(), { container: "body", cell, x: 0, y: 0 })).toBeNull();
    const target = m.getCell(r, cell);
    if (target?.content?.type === "text") target.content.text = "";
    expect(c.addChart(r, chart(), { container: "body", cell, x: 0, y: 0 })).toBe("Chart");
    expect(m.getCell(r, cell)?.content?.type).toBe("rectangle");
    expect(m.findTable(r, "Table")?.rows[1]?.height).toBe(m.mm(50));
  });

  it("follows a renamed dataset", () => {
    const r = report();
    c.addChart(r, chart(), { container: "body", x: 0, y: 0 });
    m.renameDataset(r, "Sales", "Orders");
    const item = r.body.items[0];
    expect(item?.type === "chart" && item.dataset).toBe("Orders");
  });
});

describe("tables inside tables", () => {
  const nested = () => {
    const r = report();
    r.datasets.push({ name: "Items", source: null, column_types: [], transform: null });
    const choose = (dataset: string, columns: string[]) =>
      m.newTable(r, { dataset, columns: columns.map((n) => field(n)), groupBy: null, totals: false }, m.mm(100));
    c.addTableItem(r, choose("Sales", ["id", "b"]), { container: "body", x: 0, y: 0 });
    const cell = { table: "Table", part: "body", row: 1, column: 1 } as const;
    const target = m.getCell(r, cell);
    if (target?.content?.type === "text") target.content.text = "";
    const name = c.addTableItem(r, choose("Items", ["a", "b", "c"]), { container: "body", cell, x: 0, y: 0 });
    return { r, name: name ?? "" };
  };

  it("fit their cell, which grows with them", () => {
    const { r, name } = nested();
    const [outer, inner] = [m.findTable(r, "Table"), m.findTable(r, name)];
    expect(inner?.columns).toEqual([12_666, 12_666, 12_666]);
    expect(outer?.rows[1]?.height).toBe(m.mm(13));
    const row = inner?.rows[1];
    if (!inner || !row) return;
    row.height = m.mm(30);
    m.fitTables(r, inner);
    expect(outer?.rows[1]?.height).toBe(m.mm(37));
    expect(outer?.height).toBe(m.mm(43));
  });

  it("know the rows around them", () => {
    const { r, name } = nested();
    expect(m.outerDataset(r, name)).toBe("Sales");
    expect(m.outerDataset(r, "Table")).toBeUndefined();
    expect(m.datasetAt(r, { item: name })).toBe("Items");
    expect(m.tableAround(r, name)?.name).toBe("Table");
  });

  it("are matched by a pair of fields", () => {
    expect(m.guessMatch(["id", "order_id"], ["id", "customer"], "Orders")).toEqual({ inner: "order_id", outer: "id" });
    expect(m.guessMatch(["Customer No", "name"], ["name", "customer_no"], "X")).toEqual({
      inner: "Customer No",
      outer: "customer_no",
    });
    expect(m.guessMatch(["id", "a"], ["id", "b"], "X")).toBeNull();
    const match = { inner: 'Order "No"', outer: "id" };
    expect(m.matchFilter(match)).toBe('fields["Order \\"No\\""] == outer.id');
    expect(m.readMatch(m.matchFilter(match))).toEqual(match);
    expect(m.readMatch("fields.a == outer.b && fields.c > 1")).toBeNull();
  });

  it("get a name when a script or an import left them without", () => {
    const { r, name } = nested();
    const cell = { table: "Table", part: "body", row: 1, column: 1 } as const;
    const target = m.getCell(r, cell);
    const table = m.findTable(r, name);
    if (!target || !table) return;
    const place = ["name", "x", "y", "width", "height", "visible"];
    target.content = Object.fromEntries(Object.entries(table).filter(([k]) => !place.includes(k))) as m.TableKind;
    expect(m.findItem(r, name)).toBeNull();
    m.nameTables(r);
    expect(m.findTable(r, name)?.dataset).toBe("Items");
  });
});
