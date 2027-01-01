// Everything the designer does to a report definition, as plain functions that change a
// draft in place. Nothing here knows about React or the screen.
import type {
  Border,
  Cell,
  DataType,
  Item,
  ItemKind,
  Member,
  Options,
  Report,
  SampleColumn,
  Section,
  Style,
  Tablix,
  TextPart,
} from "../types";

export const SECTIONS = ["page_header", "body", "page_footer"] as const;
export type SectionName = (typeof SECTIONS)[number];

export type Axis = "rows" | "columns";

/** Points at one cell of a table. */
export type CellRef = { table: string } & (
  | { part: "body"; row: number; column: number }
  | { part: "corner" }
  /** The header of a group or of a single row or column, by its place in the group tree. */
  | { part: "rows" | "columns"; path: number[] }
);

export type TableKind = Extract<ItemKind, { type: "tablix" }>;
export type TextKind = Extract<ItemKind, { type: "text" }>;
export type SubreportKind = Extract<ItemKind, { type: "subreport" }>;

export const mm = (value: number) => Math.round(value * 1000);

// New things

export function defaultStyle(changes: Partial<Style> = {}): Style {
  return {
    font: "sans",
    size: 9,
    bold: false,
    italic: false,
    color: "#000000",
    background: null,
    align: "auto",
    valign: "top",
    padding: 700,
    border: { top: null, right: null, bottom: null, left: null },
    ...changes,
  };
}

export function textKind(text: string, style: Partial<Style> = {}, format: string | null = null) {
  return { type: "text", text, format, style: defaultStyle(style) } satisfies TextKind;
}

export function newReport(name: string): Report {
  const section = (height: number): Section => ({ height: mm(height), items: [] });
  return {
    schema_version: 1,
    name,
    page: {
      width: mm(210),
      height: mm(297),
      margin_top: mm(15),
      margin_right: mm(15),
      margin_bottom: mm(15),
      margin_left: mm(15),
    },
    locale: {
      language: "en-US",
      currency: "USD",
      time_zone: Intl.DateTimeFormat().resolvedOptions().timeZone,
    },
    parameters: [],
    datasets: [],
    script: "",
    page_header: section(15),
    body: section(180),
    page_footer: section(10),
  };
}

/** Components that need no questions before they are added. */
export type SimpleType = Exclude<ItemKind["type"], "tablix" | "chart">;

const SIZES: Record<Exclude<ItemKind["type"], "tablix">, [number, number]> = {
  text: [50, 6],
  line: [60, 0],
  rectangle: [60, 30],
  image: [40, 20],
  barcode: [50, 15],
  chart: [110, 65],
  subreport: [120, 30],
};

const BASE_NAMES: Record<ItemKind["type"], string> = {
  text: "Text",
  line: "Line",
  rectangle: "Rectangle",
  image: "Image",
  barcode: "Barcode",
  chart: "Chart",
  tablix: "Table",
  subreport: "Subreport",
};

export function newKind(type: SimpleType): ItemKind {
  switch (type) {
    case "text":
      return textKind("Text");
    case "line":
      return { type, thickness: 250, color: "#000000" };
    case "rectangle": {
      const line: Border = { width: 250, color: "#000000" };
      return {
        type,
        background: null,
        border: { top: line, right: line, bottom: line, left: line },
        items: [],
      };
    }
    case "image":
      return { type, source: "", fit: "contain" };
    case "barcode":
      return { type, value: "12345", symbology: "code128" };
    case "subreport":
      return { type, report: "", parameters: {} };
  }
}

/** A new component of its usual size. */
export function newItem(report: Report, kind: ItemKind, x = 0, y = 0): Item {
  const [width, height] = kind.type === "tablix" ? tableSize(kind) : SIZES[kind.type].map(mm);
  return {
    name: uniqueName(report, BASE_NAMES[kind.type]),
    x,
    y,
    width: width as number,
    height: height as number,
    visible: true,
    ...kind,
  };
}

// Finding things

function* itemsIn(items: Item[]): Generator<{ item: Item; siblings: Item[] }> {
  for (const item of items) {
    yield { item, siblings: items };
    if (item.type === "rectangle") yield* itemsIn(item.items);
    if (item.type === "tablix") {
      for (const cell of cellsOf(item)) {
        if (cell.content?.type === "rectangle") yield* itemsIn(cell.content.items);
      }
    }
  }
}

export function* cellsOf(table: Tablix): Generator<Cell> {
  function* headers(members: Member[]): Generator<Cell> {
    for (const m of members) {
      if (m.header) yield m.header;
      yield* headers(m.children);
    }
  }
  yield table.corner;
  for (const row of table.rows) yield* row.cells;
  yield* headers(table.row_groups);
  yield* headers(table.column_groups);
}

export function* allItems(report: Report) {
  for (const section of SECTIONS) yield* itemsIn(report[section].items);
}

export function findItem(report: Report, name: string) {
  for (const found of allItems(report)) if (found.item.name === name) return found;
  return null;
}

export function findTable(report: Report, name: string) {
  const item = findItem(report, name)?.item;
  return item?.type === "tablix" ? item : null;
}

export function getCell(report: Report, ref: CellRef): Cell | null {
  const table = findTable(report, ref.table);
  if (!table) return null;
  if (ref.part === "corner") return table.corner;
  if (ref.part === "body") return table.rows[ref.row]?.cells[ref.column] ?? null;
  return memberAt(groupsOf(table, ref.part), ref.path)?.header ?? null;
}

export function sameCell(a: CellRef | null, b: CellRef | null) {
  return JSON.stringify(a) === JSON.stringify(b);
}

/** Where items can be put: a section, a rectangle, or a rectangle filling a cell. */
export type ContainerId = SectionName | `item:${string}` | `cell:${string}`;

export function cellContainer(ref: CellRef): ContainerId {
  return `cell:${JSON.stringify(ref)}`;
}

export function containerItems(report: Report, id: ContainerId): Item[] | null {
  if (id.startsWith("item:")) {
    const item = findItem(report, id.slice(5))?.item;
    return item?.type === "rectangle" ? item.items : null;
  }
  if (id.startsWith("cell:")) {
    const content = getCell(report, JSON.parse(id.slice(5)) as CellRef)?.content;
    return content?.type === "rectangle" ? content.items : null;
  }
  return report[id as SectionName].items;
}

/** Tables, charts and other reports fit anywhere except in page headers and footers, which are on every page. */
export function acceptsData(report: Report, id: ContainerId) {
  if (id === "page_header" || id === "page_footer") return false;
  const list = containerItems(report, id);
  return ![...itemsIn(report.page_header.items), ...itemsIn(report.page_footer.items)].some(
    ({ item }) => item.type === "rectangle" && item.items === list,
  );
}

export const needsData = (type: ItemKind["type"]) => type === "tablix" || type === "chart" || type === "subreport";

/** Whether a component, with everything in it, may be put in a container. */
function accepts(report: Report, id: ContainerId, item: Item) {
  const inside = [...itemsIn([item])];
  return !inside.some((found) => needsData(found.item.type)) || acceptsData(report, id);
}

export function uniqueName(report: Report, base: string) {
  const taken = new Set([...allItems(report)].map(({ item }) => item.name));
  if (!/\d$/.test(base) && !taken.has(base)) return base;
  const stem = base.replace(/\s*\d+$/, "");
  for (let i = 2; ; i++) if (!taken.has(`${stem} ${i}`)) return `${stem} ${i}`;
}

// Changing items

export function removeItems(report: Report, names: string[]) {
  for (const name of names) {
    const found = findItem(report, name);
    found?.siblings.splice(found.siblings.indexOf(found.item), 1);
  }
}

/** Moves an item into a container, keeping its place in the drawing order if it stays. */
export function placeItem(report: Report, name: string, to: ContainerId, x: number, y: number) {
  const found = findItem(report, name);
  const target = containerItems(report, to);
  if (!found || !target) return;
  if (target !== found.siblings && !accepts(report, to, found.item)) return;
  if (target !== found.siblings) {
    found.siblings.splice(found.siblings.indexOf(found.item), 1);
    target.push(found.item);
  }
  found.item.x = Math.max(0, Math.round(x));
  found.item.y = Math.max(0, Math.round(y));
}

/** Copies items with new names, including the names of everything inside them. */
export function insertCopies(report: Report, items: Item[], into: ContainerId, offset: number) {
  const target = containerItems(report, into);
  if (!target) return [];
  const names: string[] = [];
  for (const original of items) {
    if (!accepts(report, into, original)) continue;
    const copy = clone(original);
    copy.x += offset;
    copy.y += offset;
    target.push(copy);
    // Renamed after it is in place, so each new name sees the ones before it.
    for (const { item } of itemsIn([copy])) {
      const wanted = item.name;
      item.name = "";
      item.name = uniqueName(report, wanted);
      if (item.type === "tablix") renameGroups(report, item);
    }
    names.push(copy.name);
  }
  return names;
}

/** Changes the drawing order: later items are drawn over earlier ones. */
export function reorder(report: Report, name: string, to: "front" | "back") {
  const found = findItem(report, name);
  if (!found) return;
  const { item, siblings } = found;
  siblings.splice(siblings.indexOf(item), 1);
  if (to === "front") siblings.push(item);
  else siblings.unshift(item);
}

export type Alignment = "left" | "right" | "top" | "bottom" | "center" | "middle";

/** Lines items up with the first one, which must share a container with the rest. */
export function alignItems(report: Report, names: string[], how: Alignment) {
  const found = names.map((n) => findItem(report, n)).filter((f) => f !== null);
  const [first, ...rest] = found;
  if (!first) return;
  const a = first.item;
  for (const { item, siblings } of rest) {
    if (siblings !== first.siblings) continue;
    if (how === "left") item.x = a.x;
    if (how === "right") item.x = a.x + a.width - item.width;
    if (how === "center") item.x = a.x + Math.round((a.width - item.width) / 2);
    if (how === "top") item.y = a.y;
    if (how === "bottom") item.y = a.y + a.height - item.height;
    if (how === "middle") item.y = a.y + Math.round((a.height - item.height) / 2);
    item.x = Math.max(0, item.x);
    item.y = Math.max(0, item.y);
  }
}

// Texts with several looks

export const isBlankText = (kind: TextKind) => !kind.text.trim() && !kind.parts?.length;

/** Makes a text the first of several parts. */
export function splitText(kind: TextKind) {
  const part: TextPart = { text: kind.text };
  if (kind.format) part.format = kind.format;
  kind.parts = [part, { text: kind.text ? " text" : "Text", bold: true }];
  kind.text = "";
  kind.format = null;
}

/** Puts the parts back together, as they read but without their own looks. */
export function joinParts(kind: TextKind) {
  const parts = kind.parts ?? [];
  delete kind.parts;
  if (parts.every((p) => !p.text.startsWith("="))) {
    kind.text = parts.map((p) => p.text).join("");
    return;
  }
  const [only] = parts;
  if (only && parts.length === 1) {
    kind.text = only.text;
    kind.format = only.format ?? null;
    return;
  }
  const code = parts.map((p) => {
    if (!p.text.startsWith("=")) return JSON.stringify(p.text);
    const value = p.text.slice(1).trim();
    return p.format ? `format(${value}, ${JSON.stringify(p.format)})` : `(${value})`;
  });
  // Starting with a text, so that two numbers are not added up.
  if (parts[0]?.text.startsWith("=")) code.unshift('""');
  kind.text = `=${code.join(" + ")}`;
}

// Expressions

const PLAIN_NAME = /^[A-Za-z_]\w*$/;

/** `fields.name`, or `fields["a name"]` where the plain form is not possible. */
export function fieldRef(name: string) {
  return PLAIN_NAME.test(name) ? `fields.${name}` : `fields[${JSON.stringify(name)}]`;
}

/** The expression for a field of `dataset` where the fields at hand belong to `current`. */
export function fieldText(current: string | undefined, dataset: string, name: string) {
  return current === dataset
    ? `=${fieldRef(name)}`
    : `=first(${fieldRef(name)}, ${JSON.stringify(dataset)})`;
}

const FIELD = String.raw`fields(?:\.(\w+)|\["([^"]+)"\])`;
const JUST_FIELD = new RegExp(`^=\\s*${FIELD}\\s*$`);
const JUST_AGGREGATE = new RegExp(`^=\\s*(\\w+)\\(\\s*${FIELD}\\s*\\)\\s*$`);

/** A short stand-in for an expression on the design surface. */
export function displayText(text: string) {
  if (!text.startsWith("=")) return { text, expression: false };
  const field = JUST_FIELD.exec(text);
  if (field) return { text: `[${field[1] ?? field[2]}]`, expression: true };
  const aggregate = JUST_AGGREGATE.exec(text);
  if (aggregate) {
    return { text: `[${aggregate[1]} ${aggregate[2] ?? aggregate[3]}]`, expression: true };
  }
  return { text: `«${text.slice(1).trim()}»`, expression: true };
}

/** Whether text will turn out to be a number, which is then printed on the right. */
export function looksNumeric(text: string, format: string | null, numbers: Set<string>) {
  if (!text.startsWith("=")) return false;
  if (/^[NCPF]\d/.test(format ?? "")) return true;
  const field = JUST_FIELD.exec(text);
  if (field) return numbers.has(field[1] ?? field[2] ?? "");
  return /^=\s*(sum|avg|count|count_distinct|running_sum|row_number)\(/.test(text);
}

export function defaultFormat(type: DataType): string | null {
  if (type === "decimal") return "N2";
  return type === "date" || type === "date_time" ? "d" : null;
}

/** Turns `unit_price` or `unitPrice` into `Unit price`. */
export function heading(name: string) {
  const words = name
    .replace(/([a-z])([A-Z])/g, "$1 $2")
    .replace(/[_-]+/g, " ")
    .trim()
    .toLowerCase();
  return words.charAt(0).toUpperCase() + words.slice(1);
}

// Tables

export const groupsOf = (table: Tablix, axis: Axis) =>
  axis === "rows" ? table.row_groups : table.column_groups;
const levelsOf = (table: Tablix, axis: Axis) =>
  axis === "rows" ? table.row_header_widths : table.column_header_heights;

export const emptyCell = (): Cell => ({ col_span: 1, content: null });

export function newMember(changes: Partial<Member> = {}): Member {
  return {
    group: null,
    header: null,
    children: [],
    visible: null,
    repeat: false,
    keep_together: false,
    page_break: "none",
    ...changes,
  };
}

export function memberAt(members: Member[], path: number[]): Member | null {
  let list = members;
  let found: Member | null = null;
  for (const index of path) {
    found = list[index] ?? null;
    if (!found) return null;
    list = found.children;
  }
  return found;
}

function siblingsAt(members: Member[], path: number[]) {
  return path.length === 1 ? members : (memberAt(members, path.slice(0, -1))?.children ?? []);
}

export interface Placed {
  member: Member;
  path: number[];
  /** The rows or columns it covers. */
  from: number;
  to: number;
  /** The header rows or columns its header covers. */
  level: number;
  levelEnd: number;
  leaf: boolean;
}

const levelsBelow = (m: Member): number =>
  Math.max(0, ...m.children.map((c) => levelsBelow(c) + (c.header ? 1 : 0)));

/** Every member of an axis with its position in the grid, parents before children. */
export function placeMembers(table: Tablix, axis: Axis): Placed[] {
  const levels = levelsOf(table, axis).length;
  const out: Placed[] = [];
  let leaf = 0;
  const visit = (members: Member[], parent: number[], level: number) => {
    members.forEach((member, i) => {
      const below = levelsBelow(member);
      const placed: Placed = {
        member,
        path: [...parent, i],
        from: leaf,
        to: leaf,
        level,
        levelEnd: below === 0 ? levels : level + 1,
        leaf: member.children.length === 0,
      };
      out.push(placed);
      if (placed.leaf) leaf++;
      else visit(member.children, placed.path, level + (member.header ? 1 : 0));
      placed.to = leaf;
    });
  };
  visit(groupsOf(table, axis), [], 0);
  return out;
}

/** The member for one row or column. Tables without column groups have none for columns. */
export function leafAt(table: Tablix, axis: Axis, index: number) {
  return placeMembers(table, axis).find((p) => p.leaf && p.from === index) ?? null;
}

const sum = (values: number[]) => values.reduce((a, b) => a + b, 0);

export function tableSize(table: Tablix): [number, number] {
  return [
    sum(table.row_header_widths) + sum(table.columns),
    sum(table.column_header_heights) + sum(table.rows.map((r) => r.height)),
  ];
}

/** Keeps the item's box equal to the table drawn in it. */
export function fitTable(item: Item) {
  if (item.type === "tablix") [item.width, item.height] = tableSize(item);
}

/** Like `fitTable`, and makes room in the tables around it. */
export function fitTables(report: Report, item: Item) {
  fitTable(item);
  for (let inner = item, around = tableAround(report, item.name); around; inner = around, around = tableAround(report, around.name)) {
    for (const row of around.rows) {
      const holds = row.cells.some((c) => c.content?.type === "rectangle" && c.content.items.includes(inner));
      if (holds) row.height = Math.max(row.height, inner.y + inner.height);
    }
    fitTable(around);
  }
}

function blankRow(table: Tablix, like: number) {
  return {
    height: table.rows[like]?.height ?? mm(6),
    cells: table.columns.map(emptyCell),
  };
}

/** An empty cell that looks like its neighbour. */
function cellLike(cell: Cell | undefined): Cell {
  const content = cell?.content;
  if (content?.type !== "text") return emptyCell();
  return { col_span: 1, content: textKind("", clone(content.style)) };
}

/** Works on plain values and on drafts, which `structuredClone` refuses. */
const clone = <T>(value: T) => JSON.parse(JSON.stringify(value)) as T;

/** A new static member beside `path`, with a header if its neighbours have one. */
function addBeside(table: Tablix, axis: Axis, path: number[], after: boolean) {
  const list = siblingsAt(groupsOf(table, axis), path);
  const index = path.at(-1) as number;
  const header = list.some((m) => m.header) ? { col_span: 1, content: textKind("") } : null;
  list.splice(index + (after ? 1 : 0), 0, newMember({ header }));
}

/** Adds a row next to an existing one, inside the same group. */
export function insertRow(table: Tablix, at: number, after: boolean) {
  const leaf = leafAt(table, "rows", at);
  if (!leaf) return;
  addBeside(table, "rows", leaf.path, after);
  const row = blankRow(table, at);
  row.cells = (table.rows[at]?.cells ?? []).map(cellLike);
  table.rows.splice(at + (after ? 1 : 0), 0, row);
}

export function insertColumn(table: Tablix, at: number, after: boolean) {
  const leaf = leafAt(table, "columns", at);
  if (leaf) addBeside(table, "columns", leaf.path, after);
  const index = at + (after ? 1 : 0);
  table.columns.splice(index, 0, table.columns[at] ?? mm(25));
  for (const row of table.rows) {
    const spanning = row.cells.find((c, i) => i < index && index < i + c.col_span);
    if (spanning) spanning.col_span++;
    row.cells.splice(index, 0, spanning ? emptyCell() : cellLike(row.cells[at]));
  }
}

/** Removes a member, and any parent it leaves empty. */
function removeLeaf(members: Member[], path: number[]) {
  let at = path;
  for (;;) {
    const list = siblingsAt(members, at);
    list.splice(at.at(-1) as number, 1);
    if (list.length > 0 || at.length === 1) return;
    at = at.slice(0, -1);
  }
}

export function deleteRow(table: Tablix, at: number) {
  const leaf = leafAt(table, "rows", at);
  if (!leaf || table.rows.length === 1) return;
  removeLeaf(table.row_groups, leaf.path);
  table.rows.splice(at, 1);
  trimLevels(table, "rows");
}

export function deleteColumn(table: Tablix, at: number) {
  if (table.columns.length === 1) return;
  const leaf = leafAt(table, "columns", at);
  if (leaf) removeLeaf(table.column_groups, leaf.path);
  table.columns.splice(at, 1);
  for (const row of table.rows) {
    row.cells.forEach((cell, i) => {
      if (cell.col_span === 1 || at < i || at >= i + cell.col_span) return;
      cell.col_span--;
      // The content of a spanning cell moves on with the rest of its span.
      if (at === i) row.cells[i + 1] = cell;
    });
    row.cells.splice(at, 1);
  }
  trimLevels(table, "columns");
}

/** Drops header rows or columns that no header needs any more. */
function trimLevels(table: Tablix, axis: Axis) {
  const levels = levelsOf(table, axis);
  const needed = Math.max(
    0,
    ...groupsOf(table, axis).map((m) => levelsBelow(m) + (m.header ? 1 : 0)),
  );
  levels.splice(needed);
  if (table.row_header_widths.length === 0 || table.column_header_heights.length === 0) {
    table.corner = emptyCell();
  }
}

export function setSpan(table: Tablix, row: number, column: number, span: number) {
  const cells = table.rows[row]?.cells;
  const cell = cells?.[column];
  if (!cells || !cell) return;
  cell.col_span = Math.min(Math.max(1, span), cells.length - column);
  // Cells under a span are ignored, so an older span there would only come back later.
  for (let i = column + 1; i < column + cell.col_span; i++) cells[i] = emptyCell();
}

/** The columns hidden under a span in one row. */
export function coveredColumns(cells: Cell[]) {
  const covered = new Set<number>();
  cells.forEach((cell, i) => {
    if (covered.has(i)) return;
    for (let c = i + 1; c < i + cell.col_span; c++) covered.add(c);
  });
  return covered;
}

export function groupNames(report: Report) {
  const names: string[] = [];
  for (const { item } of allItems(report)) {
    if (item.type !== "tablix") continue;
    for (const axis of ["rows", "columns"] as const) {
      for (const { member } of placeMembers(item, axis)) if (member.group) names.push(member.group.name);
    }
  }
  return names;
}

export function uniqueGroupName(report: Report, base: string) {
  // A group and a dataset with the same name would be ambiguous as an aggregate's scope.
  const taken = new Set([...groupNames(report), ...report.datasets.map((d) => d.name)]);
  if (!taken.has(base)) return base;
  for (let i = 2; ; i++) if (!taken.has(`${base} ${i}`)) return `${base} ${i}`;
}

/** Names only have to be unique within a table, but repeats would confuse people. */
function renameGroups(report: Report, table: Tablix) {
  for (const axis of ["rows", "columns"] as const) {
    for (const { member } of placeMembers(table, axis)) {
      if (!member.group) continue;
      const wanted = member.group.name;
      member.group.name = "";
      member.group.name = uniqueGroupName(report, wanted.replace(/ \d+$/, ""));
    }
  }
}

export interface NewGroup {
  name: string;
  field: string;
  /** Shows the group's value in a heading row or column. */
  header: "none" | "row" | "column";
  totalRow: boolean;
}

/** Puts a group around an existing member. */
export function addGroup(table: Tablix, axis: Axis, path: number[], g: NewGroup) {
  if (axis === "columns" && table.column_groups.length === 0) {
    table.column_groups = table.columns.map(() => newMember());
  }
  const placed = placeMembers(table, axis).find((p) => p.path.join() === path.join());
  if (!placed) return;
  const by = fieldRef(g.field);
  const group = newMember({
    group: { name: g.name, by: [by], sort: [{ by, descending: false }], filter: null, top: null },
    children: [placed.member],
  });
  const list = siblingsAt(groupsOf(table, axis), path);
  list[path.at(-1) as number] = group;
  if (g.header === "column" || (axis === "columns" && g.header !== "none")) {
    group.header = { col_span: 1, content: textKind(`=${by}`, { bold: true }) };
    levelsOf(table, axis).splice(placed.level, 0, axis === "rows" ? mm(30) : mm(6));
  }
  if (axis === "columns") return;
  if (g.header === "row") {
    group.children.unshift(newMember());
    const row = blankRow(table, placed.from);
    const first = row.cells[0] as Cell;
    first.content = textKind(`=${by}`, { bold: true, background: "#e8eaf5" });
    if (table.column_groups.length === 0) first.col_span = table.columns.length;
    table.rows.splice(placed.from, 0, row);
  }
  if (g.totalRow) {
    const end = placed.to + (g.header === "row" ? 1 : 0);
    group.children.push(newMember());
    const row = blankRow(table, end - 1);
    fillTotals(table, row.cells, end - 1);
    table.rows.splice(end, 0, row);
  }
}

/** Sums every column whose detail cell shows a number field. */
function fillTotals(table: Tablix, cells: Cell[], detailRow: number) {
  const detail = table.rows[detailRow]?.cells ?? [];
  detail.forEach((cell, i) => {
    const content = cell.content;
    if (content?.type !== "text" || !/^[NCF]\d/.test(content.format ?? "")) return;
    const target = cells[i];
    const expression = content.text.replace(/^=\s*/, "");
    if (!target || /\b(sum|avg|min|max|count|running_sum)\(/.test(expression)) return;
    target.content = textKind(`=sum(${expression})`, { bold: true }, content.format);
  });
}

/** Removes a group but keeps its rows. The rows inside then appear once. */
export function removeGroup(table: Tablix, axis: Axis, path: number[]) {
  const members = groupsOf(table, axis);
  const member = memberAt(members, path);
  if (!member?.group) return;
  if (member.children.length === 0) {
    member.group = null;
    member.keep_together = false;
    member.page_break = "none";
    return;
  }
  siblingsAt(members, path).splice(path.at(-1) as number, 1, ...member.children);
  trimLevels(table, axis);
}

const RULE: Border = { width: 150, color: "#b7bbce" };
const HEAD: Partial<Style> = { bold: true, color: "#ffffff", background: "#26307f" };

export interface TableChoices {
  dataset: string;
  columns: SampleColumn[];
  /** Puts the rows in groups, with subtotals of the number columns. */
  groupBy: string | null;
  totals: boolean;
}

export const isNumber = (type: DataType) => type === "decimal" || type === "integer";

/** A table with a heading row that repeats on every page and one row per record. */
export function newTable(report: Report, choices: TableChoices, width: number): TableKind {
  const { dataset, groupBy } = choices;
  const columns = choices.columns.length
    ? choices.columns
    : [1, 2, 3].map((i) => ({ name: `Column ${i}`, type: "text" as DataType, blank: true }));
  const each = Math.max(mm(12), Math.floor(Math.min(width / columns.length, mm(40)) / 1000) * 1000);
  const line = { top: null, right: null, bottom: RULE, left: null };
  const cell = (content: TextKind): Cell => ({ col_span: 1, content });
  const formatOf = (type: DataType) => (type === "integer" ? null : defaultFormat(type));
  const table: TableKind = {
    type: "tablix",
    dataset,
    filter: null,
    top: null,
    columns: columns.map(() => each),
    rows: [
      {
        height: mm(6),
        cells: columns.map((c) =>
          cell(
            textKind("blank" in c ? "" : heading(c.name), {
              ...HEAD,
              align: isNumber(c.type) ? "right" : "auto",
            }),
          ),
        ),
      },
      {
        height: mm(6),
        cells: columns.map((c) =>
          cell(
            textKind("blank" in c ? "" : `=${fieldRef(c.name)}`, { border: line }, formatOf(c.type)),
          ),
        ),
      },
    ],
    row_groups: [
      newMember({ repeat: true }),
      newMember({ group: { name: uniqueGroupName(report, `${dataset} rows`), by: [], sort: [], filter: null, top: null } }),
    ],
    column_groups: [],
    row_header_widths: [],
    column_header_heights: [],
    corner: emptyCell(),
    no_rows_text: null,
  };
  const totalCells = (label: string) =>
    columns.map((c, i) => {
      const style: Partial<Style> = { bold: true, background: "#e8eaf5" };
      // Adding up identifiers is rarely wanted, so whole numbers are left to the designer.
      if (c.type === "decimal") {
        return cell(textKind(`=sum(${fieldRef(c.name)})`, style, formatOf(c.type)));
      }
      return cell(textKind(i === 0 ? label : "", style));
    });
  if (groupBy) {
    addGroup(table, "rows", [1], {
      name: uniqueGroupName(report, heading(groupBy)),
      field: groupBy,
      header: "row",
      totalRow: false,
    });
    if (choices.totals) {
      memberAt(table.row_groups, [1])?.children.push(newMember());
      table.rows.push({ height: mm(6), cells: totalCells("Subtotal") });
    }
  }
  if (choices.totals) {
    table.row_groups.push(newMember());
    table.rows.push({ height: mm(6), cells: totalCells("Total") });
  }
  return table;
}

export interface MatrixChoices {
  dataset: string;
  row: string;
  column: string;
  value: SampleColumn;
  aggregate: string;
  totals: boolean;
}

/** One row per value of a field, one column per value of another, and a figure in between. */
export function newMatrix(report: Report, m: MatrixChoices): TableKind {
  const border = { top: RULE, right: RULE, bottom: RULE, left: RULE };
  const number = m.aggregate.startsWith("count") ? "N0" : m.value.type === "integer" ? "N0" : "N2";
  const figure = (bold: boolean): Cell => ({
    col_span: 1,
    content: textKind(`=${m.aggregate}(${fieldRef(m.value.name)})`, { border, bold }, number),
  });
  const head = (text: string, style: Partial<Style> = {}): Cell => ({
    col_span: 1,
    content: textKind(text, { border, bold: true, background: "#e8eaf5", ...style }),
  });
  const group = (field: string, style: Partial<Style>) => {
    const by = fieldRef(field);
    const format = null;
    return newMember({
      group: { name: uniqueGroupName(report, heading(field)), by: [by], sort: [{ by, descending: false }], filter: null, top: null },
      header: { col_span: 1, content: { ...textKind(`=${by}`), format, style: defaultStyle({ border, bold: true, background: "#e8eaf5", ...style }) } },
    });
  };
  const total = (style: Partial<Style>) => (m.totals ? [newMember({ header: head("Total", style) })] : []);
  return {
    type: "tablix",
    dataset: m.dataset,
    filter: null,
    top: null,
    columns: [mm(24), ...(m.totals ? [mm(26)] : [])],
    rows: [
      { height: mm(6), cells: [figure(false), ...(m.totals ? [figure(true)] : [])] },
      ...(m.totals ? [{ height: mm(6), cells: [figure(true), figure(true)] }] : []),
    ],
    row_groups: [group(m.row, {}), ...total({})],
    column_groups: [group(m.column, { align: "right" }), ...total({ align: "right" })],
    row_header_widths: [mm(35)],
    column_header_heights: [mm(6)],
    corner: head(heading(m.row)),
    no_rows_text: null,
  };
}

/** Puts a field into a cell, and names the column if its heading is still blank. */
export function putField(report: Report, ref: CellRef, dataset: string, field: SampleColumn) {
  const cell = getCell(report, ref);
  const table = findTable(report, ref.table);
  if (!cell || !table) return;
  if (!table.dataset) table.dataset = dataset;
  const old = cell.content?.type === "text" ? cell.content : null;
  const repeated = ref.part === "body" && leafAt(table, "rows", ref.row);
  const inGroup = !repeated || insideGroup(table, repeated.path);
  // Outside every group there is no current record, only the dataset as a whole.
  const text =
    table.dataset === dataset && !inGroup && isNumber(field.type)
      ? `=sum(${fieldRef(field.name)})`
      : fieldText(table.dataset, dataset, field.name);
  cell.content = {
    ...textKind(text, {}, defaultFormat(field.type)),
    ...(old ? { style: old.style } : {}),
  };
  if (ref.part !== "body" || !repeated || !repeated.member.group) return;
  const above = placeMembers(table, "rows").findLast((p) => p.leaf && p.member.repeat && p.from < ref.row);
  const title = above && table.rows[above.from]?.cells[ref.column];
  if (title && (title.content === null || (title.content.type === "text" && isBlankText(title.content)))) {
    const style = title.content?.type === "text" ? title.content.style : defaultStyle({ bold: true });
    title.content = { ...textKind(heading(field.name)), style };
  }
}

function insideGroup(table: Tablix, path: number[]) {
  return path.some((_, i) => memberAt(table.row_groups, path.slice(0, i + 1))?.group);
}

// Renaming, which has to follow references

/** Renames a dataset everywhere it is used by name. */
export function renameDataset(report: Report, from: string, to: string) {
  const dataset = report.datasets.find((d) => d.name === from);
  if (!dataset) return;
  dataset.name = to;
  for (const { item } of allItems(report)) {
    if ((item.type === "tablix" || item.type === "chart") && item.dataset === from) item.dataset = to;
  }
  const follow = (options: Options | null) => {
    if (options?.from === "dataset" && options.dataset === from) options.dataset = to;
  };
  for (const p of report.parameters) {
    follow(p.options);
    if (p.default_from?.dataset === from) p.default_from.dataset = to;
  }
}

/** The nearest table around a component, if any. */
export function tableAround(report: Report, name: string) {
  let nearest: (Item & TableKind) | null = null;
  // A table comes after those around it.
  for (const { item } of allItems(report)) {
    if (item.type !== "tablix") continue;
    for (const cell of cellsOf(item)) {
      if (cell.content?.type !== "rectangle") continue;
      for (const inner of itemsIn(cell.content.items)) if (inner.item.name === name) nearest = item;
    }
  }
  return nearest;
}

// Tables inside tables

/** The dataset of the rows around a table, which its expressions call `outer`. */
export function outerDataset(report: Report, table: string) {
  const own = findTable(report, table)?.dataset;
  let around = tableAround(report, table);
  while (around && around.dataset === own) around = tableAround(report, around.name);
  return around?.dataset;
}

/** Fields of two datasets with the same value in rows that belong together. */
export interface Match {
  inner: string;
  outer: string;
}

export const matchFilter = ({ inner, outer }: Match) =>
  `${fieldRef(inner)} == ${fieldRef(outer).replace(/^fields/, "outer")}`;

/** Reads a filter that `matchFilter` wrote. Any other is left to the person who wrote it. */
export function readMatch(filter: string | null): Match | null {
  const name = String.raw`(?:\.([A-Za-z_]\w*)|\[("(?:[^"\\]|\\.)*")\])`;
  const m = new RegExp(`^fields${name}\\s*==\\s*outer${name}$`).exec(filter?.trim() ?? "");
  if (!m) return null;
  const read = (plain?: string, quoted?: string) => plain ?? (JSON.parse(quoted ?? '""') as string);
  return { inner: read(m[1], m[2]), outer: read(m[3], m[4]) };
}

/** What most likely ties two datasets together, such as `order_id` to the `id` of an order. */
export function guessMatch(inner: string[], outer: string[], around: string): Match | null {
  const plain = (name: string) => name.toLowerCase().replace(/[^a-z0-9]/g, "");
  const isKey = (name: string) => /(id|no|nr|number|code|key)$/.test(plain(name));
  const one = plain(around).replace(/s$/, "");
  for (const o of outer.filter((name) => plain(name) === "id")) {
    const i = inner.find((name) => plain(name) === `${one}id`);
    if (i) return { inner: i, outer: o };
  }
  const shared = inner.flatMap((i) => outer.filter((o) => plain(o) === plain(i) && plain(o) !== "id").map((o) => ({ inner: i, outer: o })));
  return shared.find((m) => isKey(m.inner)) ?? shared[0] ?? null;
}

/** Gives every table that fills a cell a name and a place, so that it can be edited here. */
export function nameTables(report: Report) {
  const border = { top: null, right: null, bottom: null, left: null };
  // Goes on into the tables it names, because they are found next.
  for (const { item } of allItems(report)) {
    if (item.type !== "tablix") continue;
    for (const cell of cellsOf(item)) {
      if (cell.content?.type !== "tablix") continue;
      const table = newItem(report, cell.content);
      cell.content = { type: "rectangle", background: null, border, items: [table] };
    }
  }
}

/** The dataset whose fields can be used plainly: the table's, or else the first one. */
export function datasetAt(report: Report, at: { item?: string | undefined; table?: string | undefined }) {
  const table = at.table
    ? findTable(report, at.table)
    : at.item
      ? (findTable(report, at.item) ?? tableAround(report, at.item))
      : null;
  return table?.dataset || report.datasets[0]?.name;
}

const namesInScript = (report: Report, kind: "parameter" | "dataset") =>
  [...(report.design ?? "").matchAll(new RegExp(`\\.add_${kind}\\(\\s*#\\{[^{}]*?\\bname:\\s*"([^"\\\\]+)"`, "g"))].map(
    (m) => m[1] as string,
  );

/** Datasets and parameters as far as they can be told without running the script. */
export const declaredNames = (report: Report) =>
  report.design === undefined
    ? { parameters: report.parameters.map((p) => p.name), datasets: report.datasets.map((d) => d.name) }
    : { parameters: namesInScript(report, "parameter"), datasets: namesInScript(report, "dataset") };
