// Dragging something new onto the page: a component from the palette or a field.
import { create } from "zustand";
import type { SampleColumn } from "../types";
import type { CellRef, ContainerId, SimpleType } from "./model";

export type Payload =
  | { kind: "component"; type: SimpleType | "table" | "matrix" | "chart"; label: string }
  | { kind: "field"; dataset: string; field: SampleColumn; label: string }
  | { kind: "dataset"; dataset: string; label: string };

export interface Target {
  container: ContainerId | null;
  cell: CellRef | null;
  /** Micrometres from the container's corner. */
  x: number;
  y: number;
}

interface DragState {
  payload: Payload | null;
  x: number;
  y: number;
}

export const useDrag = create<DragState>(() => ({ payload: null, x: 0, y: 0 }));

/** What lies under a point of the screen. `except` names a component to look through. */
export function targetAt(clientX: number, clientY: number, scale: number, except: string[] = []) {
  const target: Target = { container: null, cell: null, x: 0, y: 0 };
  for (const element of document.elementsFromPoint(clientX, clientY)) {
    const own = element.closest<HTMLElement>("[data-item]");
    if (own && except.some((name) => element.closest(`[data-item="${CSS.escape(name)}"]`))) continue;
    const cell = element.closest<HTMLElement>("[data-cell]");
    const box = element.closest<HTMLElement>("[data-container]");
    if (!cell && !box) continue;
    // A rectangle inside the cell is nearer than the cell around it.
    if (cell && !(box && cell.contains(box) && box !== cell)) {
      target.cell = JSON.parse(cell.dataset["cell"] ?? "null") as CellRef;
    }
    if (box) {
      const rect = box.getBoundingClientRect();
      target.container = box.dataset["container"] as ContainerId;
      target.x = (clientX - rect.left - box.clientLeft) / scale;
      target.y = (clientY - rect.top - box.clientTop) / scale;
    }
    return target;
  }
  return null;
}

const THRESHOLD = 4;

/**
 * Follows the pointer from a press until its release. The listeners are on the window,
 * because the pressed element may be replaced while dragging. A press without movement is
 * left alone, so it still counts as a click.
 */
export function followPointer(
  start: { clientX: number; clientY: number; pointerId: number },
  on: {
    begin?: () => void;
    move: (e: PointerEvent) => void;
    end: (e: PointerEvent) => void;
    cancel: () => void;
  },
) {
  let moving = false;
  const stop = () => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", up);
    window.removeEventListener("pointercancel", cancel);
    window.removeEventListener("keydown", key, true);
  };
  const move = (e: PointerEvent) => {
    if (e.pointerId !== start.pointerId) return;
    if (!moving) {
      if (Math.hypot(e.clientX - start.clientX, e.clientY - start.clientY) < THRESHOLD) return;
      moving = true;
      on.begin?.();
    }
    on.move(e);
  };
  const up = (e: PointerEvent) => {
    if (e.pointerId !== start.pointerId) return;
    stop();
    if (!moving) return;
    // The click that follows a drag must not reach the button it started on.
    const swallow = (click: MouseEvent) => {
      click.stopPropagation();
      click.preventDefault();
    };
    window.addEventListener("click", swallow, { capture: true, once: true });
    setTimeout(() => window.removeEventListener("click", swallow, true));
    on.end(e);
  };
  const cancel = () => {
    stop();
    if (moving) on.cancel();
  };
  const key = (e: KeyboardEvent) => {
    if (e.key !== "Escape") return;
    e.stopPropagation();
    cancel();
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", up);
  window.addEventListener("pointercancel", cancel);
  window.addEventListener("keydown", key, true);
}

export function startPayloadDrag(
  e: { clientX: number; clientY: number; pointerId: number; button: number },
  payload: Payload,
  drop: (payload: Payload, clientX: number, clientY: number) => void,
) {
  if (e.button !== 0) return;
  const clear = () => useDrag.setState({ payload: null });
  followPointer(e, {
    move: (p) => useDrag.setState({ payload, x: p.clientX, y: p.clientY }),
    end: (p) => {
      clear();
      drop(payload, p.clientX, p.clientY);
    },
    cancel: clear,
  });
}
