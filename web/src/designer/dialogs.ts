import { create } from "zustand";
import type { ChartRequest, TableRequest } from "./actions";
import type { ExpressionRequest } from "./ExpressionDialog";
import type { Axis } from "./model";

export type DialogRequest =
  | ({ open: "expression" } & ExpressionRequest)
  | ({ open: "table" } & TableRequest)
  | ({ open: "chart" } & ChartRequest)
  | { open: "dataset"; name: string | null }
  | { open: "parameter"; name: string | null }
  | { open: "script" }
  | { open: "group"; table: string; axis: Axis; path: number[] };

/** The dialog in front of the designer, if any. */
export const useDialog = create<{ request: DialogRequest | null }>(() => ({ request: null }));

export const openDialog = (request: DialogRequest) => useDialog.setState({ request });
export const closeDialog = () => useDialog.setState({ request: null });
