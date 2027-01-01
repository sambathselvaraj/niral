import { produce } from "immer";
import { create } from "zustand";
import { api, errorText } from "../api";
import type { Item, JsonValue, Note, Problem, Report, Sample, SampleColumn } from "../types";
import {
  type CellRef,
  type ContainerId,
  declaredNames,
  findItem,
  fitTables,
  nameTables,
  getCell,
  insertCopies,
  newReport,
  removeItems,
  type SectionName,
} from "./model";

export interface Selection {
  items: string[];
  cell: CellRef | null;
  section: SectionName | null;
}

const NOTHING: Selection = { items: [], cell: null, section: null };

interface DesignerState {
  report: Report;
  /** Which page of the app this belongs to. Null when nothing is open. */
  address: string | null;
  /** Null until the first save. */
  id: string | null;
  folderId: string;
  baseVersion: number;
  publishedVersion: number | null;
  /** The report as last saved, to know whether there is anything to save. */
  saved: Report | null;
  past: Report[];
  future: Report[];
  selection: Selection;
  zoom: number;
  snap: boolean;
  /** Fields of each dataset, as last loaded. */
  fields: Record<string, SampleColumn[]>;
  /** Why the fields of a dataset could not be loaded. */
  fieldErrors: Record<string, string>;
  /** Values used for trying out datasets and previews. */
  values: Record<string, JsonValue>;
  problems: Problem[];
  /** What is different from the report this one was imported from. */
  notes: Note[];
  /** An imported report on its way to the designer. */
  imported: { report: Report; notes: Note[] } | null;
  clipboard: Item[];
}

export const useDesigner = create<DesignerState>(() => ({
  report: newReport("New report"),
  address: null,
  id: null,
  folderId: "",
  baseVersion: 0,
  publishedVersion: null,
  saved: null,
  past: [],
  future: [],
  selection: NOTHING,
  zoom: 1,
  snap: true,
  fields: {},
  fieldErrors: {},
  values: {},
  problems: [],
  notes: [],
  imported: null,
  clipboard: [],
}));

const { setState: set, getState: get } = useDesigner;

const HISTORY = 200;
/** Changes with the same key soon after each other undo together, such as typing a name. */
const MERGE_MS = 1200;
let last = { key: "", at: 0 };

export function open(
  address: string,
  report: Report,
  from: Partial<Pick<DesignerState, "id" | "folderId" | "baseVersion" | "publishedVersion" | "notes">>,
) {
  last = { key: "", at: 0 };
  report = tidy(report);
  set({
    address,
    report,
    id: null,
    baseVersion: 0,
    publishedVersion: null,
    notes: [],
    ...from,
    saved: from.id ? report : null,
    past: [],
    future: [],
    selection: NOTHING,
    fields: {},
    fieldErrors: {},
    values: {},
    problems: [],
  });
}

/** A script keeps its tables as it writes them. */
const tidy = (report: Report) => (report.design === undefined ? produce(report, nameTables) : report);

let keys = 0;
/** A merge key for one drag, so that all of it undoes together. */
export const dragKey = () => `drag${++keys}`;

/** Applies a change to the report and remembers how to undo it. */
export function edit(change: (draft: Report) => void, mergeKey = "") {
  const next = produce(get().report, (draft) => {
    change(draft);
  });
  replace(next, mergeKey);
}

/** Puts another report in place of this one, which can be undone like any change. */
export function replace(next: Report, mergeKey = "") {
  next = tidy(next);
  const { report, past } = get();
  if (next === report) return;
  const now = Date.now();
  // A drag is one step however long it takes.
  const soon = mergeKey.includes("drag") || now - last.at < MERGE_MS;
  const merge = mergeKey !== "" && mergeKey === last.key && soon;
  last = { key: mergeKey, at: now };
  set({
    report: next,
    past: merge ? past : [...past.slice(1 - HISTORY), report],
    future: [],
  });
  keepSelectionValid();
}

function keepSelectionValid() {
  const { report, selection } = get();
  const items = selection.items.filter((name) => findItem(report, name));
  const cell = selection.cell && getCell(report, selection.cell) ? selection.cell : null;
  if (items.length !== selection.items.length || cell !== selection.cell) {
    set({ selection: { ...selection, items, cell } });
  }
}

export function undo() {
  const { report, past, future } = get();
  const previous = past.at(-1);
  if (!previous) return;
  last = { key: "", at: 0 };
  set({ report: previous, past: past.slice(0, -1), future: [report, ...future] });
  keepSelectionValid();
}

export function redo() {
  const { report, past, future } = get();
  const next = future[0];
  if (!next) return;
  last = { key: "", at: 0 };
  set({ report: next, past: [...past, report], future: future.slice(1) });
  keepSelectionValid();
}

export function select(selection: Partial<Selection>) {
  set({ selection: { ...NOTHING, ...selection } });
}

export function toggleItem(name: string) {
  const { items } = get().selection;
  select({ items: items.includes(name) ? items.filter((n) => n !== name) : [...items, name] });
}

export function editItem(name: string, change: (item: Item) => void, mergeKey = "") {
  edit(
    (draft) => {
      const item = findItem(draft, name)?.item;
      if (!item) return;
      change(item);
      fitTables(draft, item);
    },
    mergeKey && `${name}:${mergeKey}`,
  );
}

export function deleteSelection() {
  const { items, cell } = get().selection;
  if (cell) {
    edit((draft) => {
      const target = getCell(draft, cell);
      if (target) target.content = null;
    });
  } else if (items.length > 0) {
    edit((draft) => removeItems(draft, items));
  }
}

/** Items inside another selected item go along with it. */
function selectedItems() {
  const { report, selection } = get();
  const found = selection.items.map((n) => findItem(report, n)?.item).filter((i) => i !== undefined);
  const inside = (item: Item, name: string): boolean =>
    item.type === "rectangle" && item.items.some((i) => i.name === name || inside(i, name));
  return found.filter((i) => !found.some((other) => inside(other, i.name)));
}

export function copySelection() {
  const items = selectedItems();
  if (items.length > 0) set({ clipboard: items });
  return items.length;
}

/** The container new things go into: the selected section, or where the selection is. */
export function currentContainer(): ContainerId {
  const { report, selection } = get();
  if (selection.section) return selection.section;
  const name = selection.items[0] ?? selection.cell?.table;
  if (name) {
    for (const section of ["page_header", "page_footer"] as const) {
      if (report[section].items.some((i) => i.name === name)) return section;
    }
  }
  return "body";
}

export function paste(items = get().clipboard) {
  if (items.length === 0) return;
  let names: string[] = [];
  const into = currentContainer();
  edit((draft) => {
    names = insertCopies(draft, items, into, 3000);
  });
  select({ items: names });
}

export function duplicateSelection() {
  paste(selectedItems());
}

/** Moves the selected components by a distance in micrometres. */
export function nudge(dx: number, dy: number) {
  const names = selectedItems().map((i) => i.name);
  edit((draft) => {
    for (const name of names) {
      const item = findItem(draft, name)?.item;
      if (!item) continue;
      item.x = Math.max(0, item.x + dx);
      item.y = Math.max(0, item.y + dy);
    }
  }, "nudge");
}

export function isDirty(state: DesignerState) {
  return state.report !== state.saved;
}

/** Loads the first rows of a dataset as it is in `report`, saved or not. */
export function loadSample(report: Report, dataset: string, signal?: AbortSignal) {
  const { id, values } = get();
  const known = declaredNames(report).parameters.filter((name) => name in values);
  const params = Object.fromEntries(known.map((name) => [name, values[name]]));
  return api.post<Sample>("/draft/data", { report_id: id, definition: report, dataset, params }, signal);
}

/** Refreshes the fields shown for one dataset. */
export async function loadFields(dataset: string) {
  const outcome = (fields: SampleColumn[], error?: string) =>
    set((s) => {
      const others = Object.fromEntries(Object.entries(s.fieldErrors).filter(([d]) => d !== dataset));
      return {
        fields: { ...s.fields, [dataset]: fields },
        fieldErrors: error ? { ...others, [dataset]: error } : others,
      };
    });
  try {
    outcome((await loadSample(get().report, dataset)).columns);
  } catch (e) {
    outcome(get().fields[dataset] ?? [], errorText(e));
  }
}
