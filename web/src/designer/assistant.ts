import { create } from "zustand";
import { api, errorText, sentence } from "../api";
import type { AiEvent, Dataset, Report } from "../types";
import { announce } from "../ui/announce";
import { dragKey, loadFields, replace, undo, useDesigner } from "./store";

export interface Said {
  id: number;
  who: "person" | "assistant";
  text: string;
  /** What it did before or between its words. */
  did: string[];
  /** Why it stopped. */
  failed?: string;
  /** It no longer knows what was said before this. */
  forgot?: boolean;
  /** It changed the report. */
  changed?: boolean;
}

interface AssistantState {
  open: boolean;
  chat: string | null;
  said: Said[];
  /** Goes up when the panel is done changing the report, so that the preview runs again. */
  changes: number;
  /** Stops the answer that is being written. */
  stop: AbortController | null;
}

const NEW: AssistantState = { open: false, chat: null, said: [], changes: 0, stop: null };
export const useAssistant = create<AssistantState>(() => NEW);
const { setState: set, getState: get } = useAssistant;

const STEPS: Record<string, string> = {
  list_connections: "Looked for databases",
  list_tables: "Looked for tables",
  describe_table: "Looked at a table",
  list_files_and_datasets: "Looked for files and shared datasets",
  read_report: "Read the report",
  edit_report: "Changed the report",
  write_report: "Wrote the report",
  get_sample_data: "Tried out a dataset",
  preview_report: "Checked the result",
};

/** Several times the same in a row is told once. */
export function steps(did: string[]) {
  const told: { text: string; times: number }[] = [];
  for (const name of did) {
    const text = STEPS[name] ?? name;
    const last = told.at(-1);
    if (last?.text === text) last.times++;
    else told.push({ text, times: 1 });
  }
  return told.map(({ text, times }) => (times > 1 ? `${text}, ${times} times` : text));
}

let ids = 0;

/** Asks for something. The report changes while the assistant works, as one step to undo. */
export async function ask(text: string) {
  if (get().stop) return;
  const stop = new AbortController();
  const answer = ++ids;
  set((s) => ({
    stop,
    said: [...s.said, { id: ++ids, who: "person", text, did: [] }, { id: answer, who: "assistant", text: "", did: [] }],
  }));
  const update = (change: (said: Said) => Partial<Said>) =>
    set((s) => ({ said: s.said.map((m) => (m.id === answer ? { ...m, ...change(m) } : m)) }));

  const { report: before, id, folderId } = useDesigner.getState();
  const step = dragKey();
  let ended = false;
  const heard = (event: AiEvent) => {
    // The designer can be gone, or show another report, before the last lines arrive.
    if (stop.signal.aborted) return;
    switch (event.event) {
      case "started":
        if (event.fresh && get().chat) update(() => ({ forgot: true }));
        set({ chat: event.chat });
        break;
      case "text":
        update((m) => ({ text: m.text + event.text }));
        break;
      case "tool":
        // What follows is a new paragraph.
        update((m) => ({ did: [...m.did, event.name], text: m.text && `${m.text.trimEnd()}\n\n` }));
        break;
      case "report":
        replace(event.report, step);
        update(() => ({ changed: true }));
        break;
      case "done":
        ended = true;
        break;
      case "failed":
        ended = true;
        update(() => ({ failed: sentence(event.why || "it was stopped") }));
    }
  };
  try {
    const { chat } = get();
    await api.lines(
      "/ai/chat",
      { chat, report_id: id, folder_id: folderId, definition: before, text },
      stop.signal,
      heard,
    );
    if (!ended) update(() => ({ failed: "The connection was lost. Ask again to go on." }));
  } catch (e) {
    update(() => ({ failed: stop.signal.aborted ? "Stopped." : errorText(e) }));
  } finally {
    if (get().stop === stop) {
      set({ stop: null });
      if (useDesigner.getState().report !== before) changed();
      announce("The assistant is done.");
      void refreshFields(before);
    }
  }
}

/** The fields in the side panel are those of the datasets as they were. */
async function refreshFields(before: Report) {
  const { report } = useDesigner.getState();
  if (report.design !== undefined) return;
  const same = (d: Dataset) => before.datasets.some((old) => JSON.stringify(old) === JSON.stringify(d));
  for (const dataset of report.datasets.filter((d) => !same(d))) await loadFields(dataset.name);
}

export function stop() {
  get().stop?.abort();
}

/** Forgets what was said, but keeps the panel as it is. */
export function startAgain() {
  stop();
  set((s) => ({ ...NEW, open: s.open, changes: s.changes }));
}

/** For leaving the designer. */
export function leave() {
  stop();
  set(NEW);
}

/** Goes back to the report as it was last saved. Undo brings the changes back. */
export function revert() {
  const { saved } = useDesigner.getState();
  if (!saved) return;
  replace(saved);
  changed();
}

/** Takes back the last change, whoever made it. */
export function stepBack() {
  undo();
  changed();
}

function changed() {
  set((s) => ({ changes: s.changes + 1 }));
}
