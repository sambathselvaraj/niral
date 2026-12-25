import { expect, test } from "vitest";
import type { TableColumn, TableDetails, TableQuery } from "../types";
import { newReport } from "./model";
import * as t from "./tables";

const column = (name: string, type: TableColumn["type"], key = false): TableColumn => ({
  name,
  type,
  stored_as: "",
  zoned: false,
  key,
});
const orders = { schema: null, name: "orders" };
const customers = { schema: null, name: "customers" };
const link = { to: customers, on: [{ column: "customer_id", to: "id" }] };
const both = () => t.addTable(t.addTable(t.newQuery(), orders), customers, { from: "t1", link });

test("tables are linked to an earlier one", () => {
  const query = both();
  expect(query.tables.map((x) => [x.id, x.join])).toEqual([
    ["t1", null],
    ["t2", { required: false, on: [{ column: "id", to: { table: "t1", column: "customer_id" } }] }],
  ]);
  expect(t.linkedTo(query, "t1").map((x) => x.id)).toEqual(["t2"]);
  const twice = t.addTable(query, customers);
  expect(["t1", "t2", "t3"].map((id) => t.useTitle(twice, id))).toEqual(["orders", "customers", "customers (2)"]);
  // An id is never given to two tables.
  expect(t.addTable(t.removeTable(twice, "t2"), orders).tables.map((x) => x.id)).toEqual(["t1", "t3", "t2"]);
  const schemas = t.addTable(t.addTable(t.newQuery(), { schema: "a", name: "x" }), { schema: "b", name: "x" });
  expect(["t1", "t2"].map((id) => t.useTitle(schemas, id))).toEqual(["a.x", "b.x"]);
});

test("removing a table takes what used it", () => {
  let query = both();
  query = t.pickColumns(query, "t1", ["id"], true);
  query = t.pickColumns(query, "t2", ["name"], true);
  query.filters = [t.newFilter({ table: "t2", column: "name" }, undefined)];
  query.sort = [{ table: "t2", column: "name", descending: false }];
  const left = t.removeTable(query, "t2");
  expect([left.tables.length, left.columns.length, left.filters, left.sort]).toEqual([1, 1, [], []]);
});

test("a link to the whole key finds one row at most", () => {
  const details = (...columns: TableColumn[]): TableDetails => ({ columns, links: [] });
  const on = (...names: string[]) => names.map((n) => ({ column: n, to: { table: "t1", column: n } }));
  const parts = details(column("order_id", "integer", true), column("nr", "integer", true));
  expect(t.mayRepeat(parts, on("order_id"))).toBe(true);
  expect(t.mayRepeat(parts, on("order_id", "nr"))).toBe(false);
  expect(t.mayRepeat(details(column("a", "integer")), on("a"))).toBe(true);
  expect(t.mayRepeat(undefined, on("a"))).toBe(false);
});

test("column names stay unique and unchanged", () => {
  let query = both();
  query = t.pickColumns(query, "t2", ["ID", "name"], true);
  query = t.pickColumns(query, "t1", ["id", "total"], true);
  const names = (q: TableQuery) => q.columns.map((c) => c.name);
  // In the order of the tables, with the name given first left alone.
  expect(names(query)).toEqual(["orders_id", "total", "ID", "name"]);
  query = t.pickColumns(query, "t2", ["ID"], false);
  expect(names(query)).toEqual(["orders_id", "total", "name"]);
  query = t.addTable(query, customers);
  query = t.pickColumns(query, "t3", ["name"], true);
  query = t.addTable(query, customers);
  query = t.pickColumns(query, "t4", ["name"], true);
  expect(names(query).slice(-2)).toEqual(["customers_name", "customers_name_2"]);
  const long = t.pickColumns(query, "t1", ["é".repeat(50)], true).columns.find((c) => c.column.startsWith("é"));
  expect(new TextEncoder().encode(long?.name).length).toBeLessThanOrEqual(63);
});

test("without repeated rows, only chosen columns decide the order", () => {
  let query = t.pickColumns(both(), "t1", ["id", "total"], true);
  query.sort = ["id", "other"].map((c) => ({ table: "t1", column: c, descending: false }));
  query = t.setDistinct(query, true);
  expect(query.sort.map((s) => s.column)).toEqual(["id"]);
  expect(t.pickColumns(query, "t1", ["id"], false).sort).toEqual([]);
});

test("values fit their test", () => {
  const filter = { ...t.newFilter({ table: "t1", column: "id" }, column("id", "integer")), value: { fixed: "5" } };
  const list = t.setTest(filter, "one_of");
  expect(list.value).toEqual({ fixed: ["5"] });
  expect(t.setTest(list, "at_least").value).toEqual({ fixed: "5" });
  expect(t.setTest({ ...filter, optional: true }, "empty")).toMatchObject({ value: null, optional: false });
  expect(t.setTest(t.setTest(filter, "empty"), "is").value).toEqual({ fixed: null });
});

test("new parameters suit the filter", () => {
  const query = both();
  const filter = (type: TableColumn["type"], test: "is" | "one_of", parameter: string, optional = false) => ({
    ...t.newFilter({ table: "t1", column: "x" }, column("x", type)),
    test,
    value: { parameter },
    optional,
  });
  query.filters = [
    filter("date_time", "is", "day", true),
    filter("integer", "one_of", "ids"),
    filter("text", "is", ""),
  ];
  const found = t.parametersOf(query).map((p) => [p.name, p.type, p.multi, p.required]);
  expect(found).toEqual([
    ["day", "date", false, false],
    ["ids", "integer", true, true],
  ]);
  expect(t.parameterName("Unit Price", ["Unit_Price"])).toBe("Unit_Price_2");
  expect([t.parameterName("2nd", []), t.parameterName("பெயர்", [])]).toEqual(["value_2nd", "value"]);

  const report = newReport("R");
  report.datasets = [{ name: "d", source: query, column_types: [], transform: null }];
  t.renameInFilters(report, "ids", "numbers");
  expect(t.parametersOf(query).map((p) => p.name)).toEqual(["day", "numbers"]);
});
