import { notify } from "../ui/announce";
import type { DataType, Report, SampleColumn } from "../types";
import { openDialog } from "./dialogs";
import { type Payload, targetAt, type Target } from "./drag";
import { PX_PER_UM } from "./ItemView";
import { addChart, addTableItem, type ChartKind, type ChartPlace, isBlank } from "./chart";
import {
  acceptsData,
  type CellRef,
  type ContainerId,
  containerItems,
  datasetAt,
  defaultFormat,
  fieldText,
  findItem,
  findTable,
  fitTable,
  getCell,
  mm,
  needsData,
  newItem,
  newKind,
  putField,
  type SimpleType,
  type TableKind,
  textKind,
} from "./model";
import { currentContainer, edit, select, useDesigner } from "./store";

export interface Place {
  container: ContainerId;
  x: number;
  y: number;
}

/** Below everything already in the container the person is working in. */
export function freePlace(): Place {
  const container = currentContainer();
  const items = containerItems(useDesigner.getState().report, container) ?? [];
  const bottom = Math.max(0, ...items.map((i) => i.y + i.height));
  return { container, x: 0, y: items.length ? bottom + mm(2) : 0 };
}

function placeOf(target: Target): Place {
  const grid = useDesigner.getState().snap ? 1000 : 1;
  const snap = (value: number) => Math.max(0, Math.round(value / grid) * grid);
  return { container: target.container ?? "body", x: snap(target.x), y: snap(target.y) };
}

export function addComponent(type: SimpleType, wanted = freePlace()) {
  const fits = !needsData(type) || acceptsData(useDesigner.getState().report, wanted.container);
  const place = fits ? wanted : bodyPlace();
  let name = "";
  edit((draft) => {
    const item = newItem(draft, newKind(type), place.x, place.y);
    containerItems(draft, place.container)?.push(item);
    name = item.name;
  });
  select({ items: [name] });
}

export function addTable(make: (draft: Report) => TableKind, place: ChartPlace) {
  let name: string | null = null;
  edit((draft) => {
    name = addTableItem(draft, make(draft), place);
  });
  if (name) select({ items: [name] });
}

function fillCell(cell: CellRef, type: SimpleType) {
  if (type === "line") {
    notify("A cell cannot hold a line. Give the cell a border instead.", true);
    return;
  }
  edit((draft) => {
    const target = getCell(draft, cell);
    if (target) target.content = newKind(type);
  });
  select({ cell });
}

export function addField(dataset: string, field: SampleColumn, place = freePlace()) {
  let name = "";
  edit((draft) => {
    // Inside a rectangle in a table, the table's dataset is the one at hand.
    const inside = place.container.startsWith("cell:")
      ? { table: (JSON.parse(place.container.slice(5)) as CellRef).table }
      : { item: place.container.startsWith("item:") ? place.container.slice(5) : undefined };
    const text = fieldText(datasetAt(draft, inside), dataset, field.name);
    const kind = textKind(text, {}, defaultFormat(field.type));
    const item = newItem(draft, kind, place.x, place.y);
    containerItems(draft, place.container)?.push(item);
    name = item.name;
  });
  select({ items: [name] });
}

/** Puts a field in the selected cell, or on the page when no cell is selected. */
export function insertField(dataset: string, field: SampleColumn) {
  const { cell } = useDesigner.getState().selection;
  if (cell) edit((draft) => putField(draft, cell, dataset, field));
  else addField(dataset, field);
}

export interface TableRequest {
  kind: "table" | "matrix";
  place: ChartPlace;
  dataset?: string;
}

export interface ChartRequest {
  place: ChartPlace;
}

/** Tables and charts that cannot stay where they were asked for go below everything in the body. */
export function dataPlace(place: ChartPlace): ChartPlace {
  return place.cell || acceptsData(useDesigner.getState().report, place.container) ? place : bodyPlace();
}

export function insertChart(chart: ChartKind, place: ChartPlace) {
  let name: string | null = null;
  edit((draft) => {
    name = addChart(draft, chart, place);
    const table = place.cell && findTable(draft, place.cell.table);
    if (table) fitTable(table);
  });
  if (name) select({ items: [name] });
}

function bodyPlace(): Place {
  const items = useDesigner.getState().report.body.items;
  const bottom = Math.max(0, ...items.map((i) => i.y + i.height));
  return { container: "body", x: 0, y: items.length ? bottom + mm(2) : 0 };
}

/** Handles something new being dropped on the page. */
export function dropPayload(
  payload: Payload,
  clientX: number,
  clientY: number,
  ask: { table: (request: TableRequest) => void; chart: (request: ChartRequest) => void },
) {
  const target = targetAt(clientX, clientY, PX_PER_UM * useDesigner.getState().zoom);
  if (!target) return;
  const { cell } = target;
  const place = placeOf(target);
  /** Where a table or chart goes, unless it is a cell that is taken. */
  const free = () => {
    const taken = cell && getCell(useDesigner.getState().report, cell);
    if (!taken || isBlank(taken)) return dataPlace(cell ? { ...place, cell } : place);
    notify("This cell already has something in it. Empty it first, or set it to free layout.", true);
    return null;
  };
  if (payload.kind === "dataset") {
    const at = free();
    if (at) ask.table({ kind: "table", place: at, dataset: payload.dataset });
  } else if (payload.kind === "field") {
    if (cell) {
      edit((draft) => putField(draft, cell, payload.dataset, payload.field));
      select({ cell });
    } else addField(payload.dataset, payload.field, place);
  } else if (payload.type === "table" || payload.type === "matrix") {
    const at = free();
    if (at) ask.table({ kind: payload.type, place: at });
  } else if (payload.type === "chart") {
    const at = free();
    if (at) ask.chart({ place: at });
  } else if (cell) fillCell(cell, payload.type);
  else addComponent(payload.type, place);
}

export function selectAll() {
  const { report } = useDesigner.getState();
  const container = currentContainer();
  select({ items: (containerItems(report, container) ?? []).map((i) => i.name) });
}

/** Selects what a problem is about. Problems name the component before the first comma. */
export function selectProblem(component: string) {
  const { report } = useDesigner.getState();
  const name = component.split(",")[0] ?? "";
  if (!findItem(report, name)) return;
  const cell = /^.+, row (\d+), column (\d+)/.exec(component);
  if (cell) {
    select({ cell: { table: name, part: "body", row: Number(cell[1]) - 1, column: Number(cell[2]) - 1 } });
  } else select({ items: [name] });
}

/**
 * Where a note about an imported report leads: to a component, a dataset or a parameter.
 * Null if it is about something that is not there any more.
 */
export function noted(report: Report, name: string): (() => void) | null {
  // Text in a cell has no name of its own, so it leads to the table.
  const item = / \(in (.+)\)$/.exec(name)?.[1] ?? name;
  if (findItem(report, item)) return () => select({ items: [item] });
  if (report.datasets.some((d) => d.name === name)) return () => openDialog({ open: "dataset", name });
  if (report.parameters.some((p) => p.name === name)) return () => openDialog({ open: "parameter", name });
  return null;
}

export const TYPE_NAMES: Record<DataType, string> = {
  text: "Text",
  integer: "Whole number",
  decimal: "Decimal number",
  boolean: "Yes or no",
  date: "Date",
  date_time: "Date and time",
};
export const TYPE_OPTIONS = Object.entries(TYPE_NAMES) as [DataType, string][];
