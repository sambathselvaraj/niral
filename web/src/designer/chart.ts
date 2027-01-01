// What the designer does to charts, as plain functions that change a draft in place.
import type { Cell, Chart, ChartForm, DataType, Report, SampleColumn } from "../types";
import {
  acceptsChart,
  cellContainer,
  type CellRef,
  type ContainerId,
  containerItems,
  fieldRef,
  findTable,
  getCell,
  heading,
  isBlankText,
  isNumber,
  mm,
  newItem,
} from "./model";

export type ChartKind = { type: "chart" } & Chart;

export const FORMS = [
  ["column", "Columns"],
  ["bar", "Bars"],
  ["line", "Lines"],
  ["pie", "Pie"],
] as const satisfies readonly (readonly [ChartForm, string])[];

/** The colors charts use by themselves, in order. The engine has the same list. */
export const CHART_COLORS = ["#3142c4", "#f0480f", "#45b4da", "#a3216f", "#e0a100", "#8a4513", "#8f72e3"];

export type Period = "day" | "month" | "quarter" | "year";

export interface ChartChoices {
  form: ChartForm;
  dataset: string;
  category: SampleColumn;
  /** For dates: how much time one category covers. */
  period: Period;
  aggregate: string;
  value: SampleColumn | undefined;
  split: string | null;
}

export const isDate = (type: DataType) => type === "date" || type === "date_time";

export const canSplit = (form: ChartForm) => form !== "pie";
export const canStack = (form: ChartForm) => form === "column" || form === "bar";

/** The category of a date, and how to print it. */
function periodOf(field: SampleColumn, period: Period): [string, string | null] {
  const ref = fieldRef(field.name);
  if (!isDate(field.type)) return [ref, null];
  switch (period) {
    case "year":
      return [`${ref}.year`, null];
    case "quarter":
      return [`\`${"$"}{${ref}.year} Q${"$"}{${ref}.quarter}\``, null];
    case "month":
      return [`start_of_month(${ref})`, "MMM yyyy"];
    case "day":
      return [field.type === "date" ? ref : `date_of(${ref})`, "d"];
  }
}

export function newChart(c: ChartChoices): ChartKind {
  const counts = c.aggregate === "count" || !c.value;
  const value = counts ? "count()" : `${c.aggregate}(${fieldRef(c.value?.name ?? "")})`;
  const [category, format] = periodOf(c.category, c.period);
  const ordered = isDate(c.category.type) || isNumber(c.category.type);
  const chart: ChartKind = {
    type: "chart",
    dataset: c.dataset,
    filter: null,
    form: c.form,
    category,
    category_format: format,
    category_filter: null,
    top: null,
    sort: [],
    series: c.split && canSplit(c.form) ? fieldRef(c.split) : null,
    values: [{ value, label: counts ? "Count" : heading(c.value?.name ?? "") }],
    format: counts || c.value?.type === "integer" ? "N0" : null,
    title: `${counts ? "Count" : heading(c.value?.name ?? "")} by ${heading(c.category.name).toLowerCase()}`,
    legend: c.form === "pie" ? "right" : "bottom",
    stacked: false,
    show_values: false,
    other_label: "Other",
    colors: [],
    text_size: 8,
    no_rows_text: "Nothing to show",
  };
  // Time and numbers run in order. Names are easiest to compare from large to small.
  if (ordered) setOrder(chart, "name");
  else if (c.form === "bar" || c.form === "pie") setOrder(chart, "largest");
  return chart;
}

export type Order = "data" | "name" | "largest" | "smallest" | "custom";

export function orderOf(chart: Chart): Order {
  const [first, ...rest] = chart.sort;
  if (!first) return "data";
  if (rest.length > 0) return "custom";
  if (first.by === chart.category) return first.descending ? "custom" : "name";
  if (first.by === chart.values[0]?.value) return first.descending ? "largest" : "smallest";
  return "custom";
}

export function setOrder(chart: Chart, order: Order) {
  const value = chart.values[0]?.value ?? "";
  if (order === "data") chart.sort = [];
  if (order === "name") chart.sort = [{ by: chart.category, descending: false }];
  if (order === "largest") chart.sort = [{ by: value, descending: true }];
  if (order === "smallest") chart.sort = [{ by: value, descending: false }];
}

/** Changes a chart without losing the order that was chosen for it. */
export function keepOrder(chart: Chart, change: (chart: Chart) => void) {
  const order = orderOf(chart);
  const ranked = chart.top?.by === chart.values[0]?.value;
  change(chart);
  setOrder(chart, order);
  const value = chart.values[0]?.value;
  if (chart.top && ranked && value) chart.top.by = value;
}

export function setForm(chart: Chart, form: ChartForm) {
  chart.form = form;
  if (form !== "pie") return;
  chart.series = null;
  chart.values.splice(1);
}

/** Where a new chart can go: here, in an empty cell, or else at the end of the body. */
export interface ChartPlace {
  container: ContainerId;
  cell?: CellRef;
  x: number;
  y: number;
}

/** Whether a cell shows nothing. New tables have cells that hold blank text. */
export const isBlank = (cell: Cell) => !cell.content || (cell.content.type === "text" && isBlankText(cell.content));

/** Adds a chart and returns its name. */
export function addChart(report: Report, chart: ChartKind, place: ChartPlace) {
  const { cell } = place;
  let container = place.container;
  const item = newItem(report, chart, place.x, place.y);
  const { page } = report;
  if (cell) {
    // A chart needs a rectangle around it in a cell, and room to be read.
    const table = findTable(report, cell.table);
    const target = getCell(report, cell);
    if (!table || !target || !isBlank(target)) return null;
    const border = { top: null, right: null, bottom: null, left: null };
    target.content = { type: "rectangle", background: null, border, items: [] };
    container = cellContainer(cell);
    Object.assign(item, { x: mm(1), y: mm(1) });
    if (cell.part === "body") {
      const row = table.rows[cell.row];
      const columns = table.columns.slice(cell.column, cell.column + target.col_span);
      item.width = Math.max(mm(20), columns.reduce((a, b) => a + b, 0) - mm(2));
      item.height = mm(48);
      if (row) row.height = Math.max(row.height, mm(50));
    }
  } else if (container === "body") {
    const room = page.width - page.margin_left - page.margin_right - item.x;
    item.width = Math.max(mm(30), Math.min(item.width, room));
  }
  if (!acceptsChart(report, container)) return null;
  containerItems(report, container)?.push(item);
  return item.name;
}
