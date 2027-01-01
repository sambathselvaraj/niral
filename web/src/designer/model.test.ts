import { describe, expect, it } from "vitest";
import type { Report, SampleColumn, Tablix } from "../types";
import * as m from "./model";

const field = (name: string, type: SampleColumn["type"] = "text") => ({ name, type });
const COLUMNS = [field("sold", "date"), field("product"), field("amount", "decimal")];

function withTable(choices: Partial<m.TableChoices> = {}) {
  const report = m.newReport("R");
  report.datasets.push({ name: "Sales", source: null, column_types: [], transform: null });
  const kind = m.newTable(
    report,
    { dataset: "Sales", columns: COLUMNS, groupBy: null, totals: false, ...choices },
    m.mm(180),
  );
  const item = m.newItem(report, kind);
  report.body.items.push(item);
  const table = m.findTable(report, "Table");
  if (!table) throw new Error("no table");
  return { report, table };
}

/** The rules the engine enforces on every table. */
function check(table: Tablix) {
  const leaves = (axis: m.Axis) => m.placeMembers(table, axis).filter((p) => p.leaf).length;
  expect(leaves("rows")).toBe(table.rows.length);
  if (table.column_groups.length) expect(leaves("columns")).toBe(table.columns.length);
  for (const row of table.rows) {
    expect(row.cells.length).toBe(table.columns.length);
    row.cells.forEach((c, i) => expect(i + c.col_span).toBeLessThanOrEqual(table.columns.length));
  }
  for (const axis of ["rows", "columns"] as const) {
    const levels = axis === "rows" ? table.row_header_widths : table.column_header_heights;
    for (const p of m.placeMembers(table, axis)) {
      if (p.member.header) expect(p.level).toBeLessThan(levels.length);
    }
  }
}

const texts = (table: Tablix) =>
  table.rows.map((r) => r.cells.map((c) => (c.content?.type === "text" ? c.content.text : null)));

describe("tables", () => {
  it("start with a repeating heading and one row per record", () => {
    const { table } = withTable();
    check(table);
    expect(texts(table)).toEqual([
      ["Sold", "Product", "Amount"],
      ["=fields.sold", "=fields.product", "=fields.amount"],
    ]);
    expect(table.row_groups.map((g) => [g.repeat, g.group?.by])).toEqual([
      [true, undefined],
      [false, []],
    ]);
  });

  it("can group and total", () => {
    const { table } = withTable({ groupBy: "region", totals: true });
    check(table);
    expect(texts(table)).toEqual([
      ["Sold", "Product", "Amount"],
      ["=fields.region", null, null],
      ["=fields.sold", "=fields.product", "=fields.amount"],
      ["Subtotal", "", "=sum(fields.amount)"],
      ["Total", "", "=sum(fields.amount)"],
    ]);
    expect(table.rows[1]?.cells[0]?.col_span).toBe(3);
    expect(m.memberAt(table.row_groups, [1])?.children.length).toBe(3);
  });

  it("keep rows and groups in step while rows come and go", () => {
    const { table } = withTable({ groupBy: "region", totals: true });
    m.insertRow(table, 2, true);
    check(table);
    expect(m.leafAt(table, "rows", 3)?.path).toEqual([1, 2]);
    // Emptying a group removes the group.
    for (let i = 0; i < 4; i++) m.deleteRow(table, 1);
    check(table);
    expect(table.row_groups.length).toBe(2);
    m.deleteRow(table, 0);
    m.deleteRow(table, 0);
    expect(table.rows.length).toBe(1);
  });

  it("keep spans whole while columns come and go", () => {
    const { table } = withTable({ groupBy: "region" });
    const title = () => table.rows[1]?.cells[0];
    m.insertColumn(table, 0, true);
    check(table);
    expect(title()?.col_span).toBe(4);
    m.deleteColumn(table, 0);
    check(table);
    expect(title()?.col_span).toBe(3);
    expect(title()?.content).toMatchObject({ text: "=fields.region" });
    // The new column looks like the one it was added to.
    m.insertColumn(table, 1, true);
    expect(table.rows[0]?.cells[2]?.content).toMatchObject({ text: "", style: { background: "#26307f" } });
    m.deleteColumn(table, 2);
    m.setSpan(table, 1, 0, 99);
    expect(title()?.col_span).toBe(3);
    expect([...m.coveredColumns(table.rows[1]?.cells ?? [])]).toEqual([1, 2]);
  });

  it("can put a group around rows and take it away again", () => {
    const { table } = withTable();
    const before = structuredClone(table);
    const detail = m.leafAt(table, "rows", 1);
    m.addGroup(table, "rows", detail?.path ?? [], {
      name: "Product",
      field: "product",
      header: "column",
      totalRow: true,
    });
    check(table);
    expect(table.row_header_widths.length).toBe(1);
    expect(texts(table)[2]).toEqual([null, null, "=sum(fields.amount)"]);
    m.removeGroup(table, "rows", [1]);
    check(table);
    m.deleteRow(table, 2);
    expect(table).toEqual(before);
  });

  it("can group columns", () => {
    const { table } = withTable();
    m.addGroup(table, "columns", [2], { name: "Y", field: "year", header: "column", totalRow: false });
    check(table);
    expect(table.column_header_heights.length).toBe(1);
    m.insertColumn(table, 2, true);
    check(table);
    m.deleteColumn(table, 3);
    m.deleteColumn(table, 2);
    check(table);
    expect(table.column_header_heights.length).toBe(0);
  });

  it("come as matrices too", () => {
    const report = m.newReport("R");
    const kind = m.newMatrix(report, {
      dataset: "Sales",
      row: "region",
      column: "year",
      value: field("amount", "decimal"),
      aggregate: "sum",
      totals: true,
    });
    check(kind);
    const [rows, columns] = [m.placeMembers(kind, "rows"), m.placeMembers(kind, "columns")];
    expect(rows.map((r) => [r.from, r.to, r.level, r.levelEnd])).toEqual([
      [0, 1, 0, 1],
      [1, 2, 0, 1],
    ]);
    expect(columns.length).toBe(2);
    m.insertRow(kind, 0, true);
    check(kind);
    expect(kind.row_groups[1]?.header).not.toBeNull();
  });

  it("take dropped fields", () => {
    const { report, table } = withTable({ columns: [], totals: true });
    m.putField(report, { table: "Table", part: "body", row: 1, column: 1 }, "Sales", field("unit price", "decimal"));
    m.putField(report, { table: "Table", part: "body", row: 2, column: 1 }, "Sales", field("qty", "integer"));
    expect(texts(table).map((r) => r[1])).toEqual([
      "Unit price",
      '=fields["unit price"]',
      "=sum(fields.qty)",
    ]);
    expect(table.rows[0]?.cells[1]?.content).toMatchObject({ style: { background: "#26307f" } });
    // A field of another dataset has no current record here.
    m.putField(report, { table: "Table", part: "body", row: 1, column: 0 }, "Other", field("rate"));
    expect(texts(table)[1]?.[0]).toBe('=first(fields.rate, "Other")');
  });
});

describe("items", () => {
  const add = (report: Report, type: m.SimpleType, x = 0, y = 0) => {
    const item = m.newItem(report, m.newKind(type), x, y);
    report.body.items.push(item);
    return item;
  };

  it("get names of their own", () => {
    const report = m.newReport("R");
    expect([add(report, "text"), add(report, "text"), add(report, "line")].map((i) => i.name)).toEqual([
      "Text",
      "Text 2",
      "Line",
    ]);
  });

  it("move between containers, but tables stay out of headers", () => {
    const { report } = withTable();
    add(report, "text");
    add(report, "rectangle");
    m.placeItem(report, "Text", "item:Rectangle", 1000.4, -5);
    expect(m.containerItems(report, "item:Rectangle")).toMatchObject([{ name: "Text", x: 1000, y: 0 }]);
    m.placeItem(report, "Table", "page_header", 0, 0);
    expect(report.page_header.items).toEqual([]);
    m.placeItem(report, "Table", "item:Rectangle", 0, 0);
    expect(m.containerItems(report, "item:Rectangle")?.length).toBe(2);
  });

  it("can live in a rectangle inside a cell", () => {
    const { report, table } = withTable();
    const ref: m.CellRef = { table: "Table", part: "body", row: 1, column: 0 };
    const cell = m.getCell(report, ref);
    if (cell) cell.content = m.newKind("rectangle");
    const inside = m.cellContainer(ref);
    add(report, "text");
    m.placeItem(report, "Text", inside, 0, 0);
    expect(m.findItem(report, "Text")?.siblings).toBe(m.containerItems(report, inside));
    expect(m.acceptsData(report, inside)).toBe(true);
    m.removeItems(report, ["Text"]);
    expect(m.findItem(report, "Text")).toBeNull();
    check(table);
  });

  it("are copied with new names all the way down", () => {
    const { report } = withTable({ groupBy: "region" });
    const box = add(report, "rectangle");
    m.placeItem(report, "Table", "item:Rectangle", 0, 0);
    const [copy] = m.insertCopies(report, [box], "body", 2000);
    expect(copy).toBe("Rectangle 2");
    expect([...m.allItems(report)].map((i) => i.item.name)).toEqual([
      "Rectangle",
      "Table",
      "Rectangle 2",
      "Table 2",
    ]);
    const groups = m.groupNames(report);
    expect(new Set(groups).size).toBe(groups.length);
  });

  it("line up with the first one", () => {
    const report = m.newReport("R");
    add(report, "text", 5000, 5000);
    add(report, "image", 9000, 30000);
    m.alignItems(report, ["Text", "Image"], "right");
    expect(m.findItem(report, "Image")?.item.x).toBe(15000);
  });
});

it("shows short stand-ins for expressions", () => {
  expect(m.displayText("Total").text).toBe("Total");
  expect(m.displayText("=fields.qty").text).toBe("[qty]");
  expect(m.displayText('=fields["Unit Price"]').text).toBe("[Unit Price]");
  expect(m.displayText("=sum(fields.qty)").text).toBe("[sum qty]");
  expect(m.displayText("=fields.a + 1").text).toBe("«fields.a + 1»");
  expect(m.heading("unitPrice")).toBe("Unit price");
});

it("knows which text will be a number", () => {
  const numbers = new Set(["qty"]);
  const cases: [string, string | null][] = [["=fields.qty", null], ["=fields.name", null], ["=fields.rate", "P1"], ["=count()", null], ["12", null]];
  expect(cases.map(([text, format]) => m.looksNumeric(text, format, numbers))).toEqual([true, false, true, true, false]);
});

it("renames datasets with everything that names them", () => {
  const { report, table } = withTable();
  report.parameters.push({
    default_from: { dataset: "Sales", value: "id" },
    name: "p",
    label: "",
    type: "text",
    multi: false,
    required: false,
    default: null,
    options: { from: "dataset", dataset: "Sales", value: "id", label: "id" },
  });
  m.renameDataset(report, "Sales", "Orders");
  expect(table.dataset).toBe("Orders");
  expect(report.parameters[0]?.options).toMatchObject({ dataset: "Orders" });
  expect(report.parameters[0]?.default_from).toEqual({ dataset: "Orders", value: "id" });
});

it("splits a text into parts and joins them again", () => {
  const kind = m.textKind("=fields.qty", {}, "N2");
  const text: m.TextKind = kind;
  m.splitText(text);
  expect(text.parts).toEqual([
    { text: "=fields.qty", format: "N2" },
    { text: " text", bold: true },
  ]);
  expect([text.text, text.format, m.isBlankText(text)]).toEqual(["", null, false]);
  m.joinParts(text);
  expect([text.text, text.parts]).toEqual(['="" + format(fields.qty, "N2") + " text"', undefined]);

  const fixed: m.TextKind = { ...m.textKind(""), parts: [{ text: "One" }, { text: "\ntwo", color: "red" }] };
  m.joinParts(fixed);
  expect(fixed.text).toBe("One\ntwo");
});
