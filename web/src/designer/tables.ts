import type {
  ColumnRef,
  DataType,
  Filter,
  JoinPair,
  Link,
  Parameter,
  PickedColumn,
  Report,
  Source,
  TableColumn,
  TableDetails,
  TableName,
  TableQuery,
  Test,
} from "../types";
import { heading } from "./model";

export type TableSource = Extract<Source, { type: "tables" }>;

/** The columns and links of each table, under its `tableKey`. Absent until they are loaded. */
export type Known = ReadonlyMap<string, TableDetails>;

export const newQuery = (): TableSource => ({
  type: "tables",
  connection: "",
  tables: [],
  columns: [],
  filters: [],
  any: false,
  sort: [],
  distinct: false,
});

/** What people call a table. */
export const tableTitle = (t: TableName) => (t.schema ? `${t.schema}.${t.name}` : t.name);
export const tableKey = (t: TableName) => JSON.stringify([t.schema, t.name]);
const sameColumn = (a: ColumnRef, b: ColumnRef) => a.table === b.table && a.column === b.column;

/** Tells two uses of the same table apart. */
export function useTitle(query: TableQuery, id: string) {
  const at = query.tables.findIndex((t) => t.id === id);
  const table = query.tables[at];
  if (!table) return "removed table";
  const earlier = query.tables.slice(0, at).filter((t) => tableKey(t) === tableKey(table)).length;
  const alike = query.tables.some((t) => t.name === table.name && t.schema !== table.schema);
  return (alike ? tableTitle(table) : table.name) + (earlier ? ` (${earlier + 1})` : "");
}

/** Adds a table, linked to one that is there if `link` says how. */
export function addTable<Q extends TableQuery>(query: Q, table: TableName, link?: { from: string; link: Link }): Q {
  let n = 1;
  while (query.tables.some((t) => t.id === `t${n}`)) n++;
  const on = (link?.link.on ?? []).map((p) => ({ column: p.to, to: { table: link?.from ?? "", column: p.column } }));
  const join = query.tables.length ? { required: false, on } : null;
  const { schema, name } = table;
  return { ...query, tables: [...query.tables, { id: `t${n}`, schema, name, join }] };
}

/** The tables that are linked to this one, which must go first. */
export const linkedTo = (query: TableQuery, id: string) =>
  query.tables.filter((t) => t.join?.on.some((p) => p.to.table === id));

export function removeTable<Q extends TableQuery>(query: Q, id: string): Q {
  const tables = query.tables.filter((t) => t.id !== id);
  return {
    ...query,
    tables: tables.map((t, i) => (i ? t : { ...t, join: null })),
    columns: query.columns.filter((c) => c.table !== id),
    filters: query.filters.filter((f) => f.table !== id),
    sort: query.sort.filter((s) => s.table !== id),
  };
}

/** Whether one row can find several in the joined table, which would count it several times. */
export function mayRepeat(details: TableDetails | undefined, on: JoinPair[]) {
  if (!details || !on.length) return false;
  const key = details.columns.filter((c) => c.key);
  return !key.length || !key.every((k) => on.some((p) => p.column === k.name));
}

const bytes = (text: string) => new TextEncoder().encode(text).length;

/** A free name for a column, which stays the same whatever is added later. */
function nameFor(query: TableQuery, { table, column }: ColumnRef) {
  const taken = new Set(query.columns.map((c) => c.name.toLowerCase()));
  // PostgreSQL allows 63 bytes. Some are kept for a number.
  const short = (text: string) => {
    let cut = text;
    while (bytes(cut) > 60) cut = [...cut].slice(0, -1).join("");
    return cut;
  };
  const first = bytes(column) <= 63 ? column : short(column);
  if (!taken.has(first.toLowerCase())) return first;
  const base = short(`${query.tables.find((t) => t.id === table)?.name ?? "other"}_${column}`);
  let name = base;
  for (let n = 2; taken.has(name.toLowerCase()); n++) name = `${base}_${n}`;
  return name;
}

/** Chooses columns of one table, or lets go of them. The order is that of the tables. */
export function pickColumns<Q extends TableQuery>(query: Q, table: string, names: string[], on: boolean): Q {
  let next = query;
  if (on) {
    for (const column of names) {
      const from: ColumnRef = { table, column };
      if (next.columns.some((c) => sameColumn(c, from))) continue;
      const picked: PickedColumn = { ...from, name: nameFor(next, from) };
      const rank = (c: ColumnRef) => next.tables.findIndex((t) => t.id === c.table);
      const after = next.columns.findIndex((c) => rank(c) > rank(from));
      next = { ...next, columns: next.columns.toSpliced(after < 0 ? next.columns.length : after, 0, picked) };
    }
    return next;
  }
  const gone = (c: ColumnRef) => c.table === table && names.includes(c.column);
  const columns = query.columns.filter((c) => !gone(c));
  // Repeated rows can only be left out if the order depends on what is shown.
  return { ...query, columns, sort: query.distinct ? query.sort.filter((s) => !gone(s)) : query.sort };
}

export function setDistinct<Q extends TableQuery>(query: Q, distinct: boolean): Q {
  const sort = distinct ? query.sort.filter((s) => query.columns.some((c) => sameColumn(c, s))) : query.sort;
  return { ...query, distinct, sort };
}

export const refKey = (c: ColumnRef) => JSON.stringify([c.table, c.column]);

export function refOf(key: string): ColumnRef {
  const [table = "", column = ""] = JSON.parse(key) as string[];
  return { table, column };
}

export function columnAt(query: TableQuery, known: Known, ref: ColumnRef): TableColumn | undefined {
  const table = query.tables.find((t) => t.id === ref.table);
  return table && known.get(tableKey(table))?.columns.find((c) => c.name === ref.column);
}

const ALWAYS = [
  ["empty", "is empty"],
  ["not_empty", "is not empty"],
] as const;
const LISTS = [
  ["one_of", "is one of"],
  ["not_one_of", "is none of"],
] as const;
const NUMBERS = [
  ["is", "is"],
  ["is_not", "is not"],
  ["at_least", "is at least"],
  ["at_most", "is at most"],
  ["more_than", "is more than"],
  ["less_than", "is less than"],
  ...LISTS,
  ...ALWAYS,
] as const;
const DAYS = [
  ["is", "is on"],
  ["is_not", "is not on"],
  ["at_least", "is on or after"],
  ["at_most", "is on or before"],
  ["more_than", "is after"],
  ["less_than", "is before"],
  ...LISTS,
  ...ALWAYS,
] as const;

export const TESTS: Record<DataType, readonly (readonly [Test, string])[]> = {
  text: [
    ["is", "is"],
    ["is_not", "is not"],
    ["contains", "contains"],
    ["starts_with", "starts with"],
    ...LISTS,
    ...ALWAYS,
  ],
  integer: NUMBERS,
  decimal: NUMBERS,
  date: DAYS,
  date_time: DAYS,
  boolean: [["is", "is"], ["is_not", "is not"], ...ALWAYS],
};

export const takesValue = (test: Test) => test !== "empty" && test !== "not_empty";
export const takesList = (test: Test) => test === "one_of" || test === "not_one_of";
/** What to ask for. A day covers all of its times. */
export const askFor = (type: DataType): DataType => (type === "date_time" ? "date" : type);

export function newFilter(ref: ColumnRef, column: TableColumn | undefined): Filter {
  const type = column?.type ?? "text";
  return { ...ref, type, zoned: column?.zoned ?? false, test: "is", value: { fixed: null }, optional: false };
}

/** Changes the test, keeping the value if it still makes sense. */
export function setTest(filter: Filter, test: Test): Filter {
  if (!takesValue(test)) return { ...filter, test, value: null, optional: false };
  const { value } = filter;
  if (value && "parameter" in value) return { ...filter, test, value };
  const fixed = value?.fixed ?? null;
  const first = Array.isArray(fixed) ? (fixed[0] ?? null) : fixed;
  const list = Array.isArray(fixed) ? fixed : fixed === null ? null : [fixed];
  return { ...filter, test, value: { fixed: takesList(test) ? list : first } };
}

/** The parameters its filters name, as they have to be if the report does not have them yet. */
export function parametersOf(query: TableQuery): Parameter[] {
  const found: Parameter[] = [];
  for (const f of query.filters) {
    const name = f.value && "parameter" in f.value ? f.value.parameter : "";
    if (!name || found.some((p) => p.name === name)) continue;
    found.push({
      name,
      label: heading(name),
      type: askFor(f.type),
      multi: takesList(f.test),
      // Only asked for if the query needs it.
      required: !f.optional,
      default: null,
      options: null,
    });
  }
  return found;
}

/** A parameter name for a column, unlike those in `taken`. */
export function parameterName(column: string, taken: string[]) {
  const word = column.replace(/[^A-Za-z0-9_]+/g, "_").replace(/^_+|_+$/g, "");
  const base = /^[A-Za-z]/.test(word) ? word : `value${word && `_${word}`}`;
  let name = base;
  for (let n = 2; taken.includes(name); n++) name = `${base}_${n}`;
  return name;
}

/** Filters follow a parameter to its new name. */
export function renameInFilters(report: Report, from: string, to: string) {
  for (const { source } of report.datasets) {
    if (source?.type !== "tables") continue;
    for (const f of source.filters) {
      if (f.value && "parameter" in f.value && f.value.parameter === from) f.value.parameter = to;
    }
  }
}
