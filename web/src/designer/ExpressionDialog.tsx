import { produce } from "immer";
import { useMemo, useRef, useState } from "react";
import { api, errorText, problemText } from "../api";
import type { Problem, Report } from "../types";
import { Button, Dialog } from "../ui";
import { CodeEditor, type Suggestion } from "../ui/CodeEditor";
import { fieldRef, findTable, groupNames, outerDataset, tableAround } from "./model";
import { useDesigner } from "./store";

const FUNCTIONS: [string, string][] = [
  ["sum(fields.amount)", "Total of a field. Add a group name for a wider total."],
  ["avg(fields.amount)", "Average"],
  ["min(fields.amount)", "Smallest"],
  ["max(fields.amount)", "Largest"],
  ["count()", "Number of rows"],
  ["count_distinct(fields.name)", "Number of different values"],
  ["first(fields.name)", "Value in the first row"],
  ["last(fields.name)", "Value in the last row"],
  ["running_sum(fields.amount)", "Total up to this row"],
  ["row_number()", "Number of this row"],
  ['lookup(fields.id, "Dataset", "id", "name")', "Find a value in another dataset"],
  ['format(value, "N2")', "Number or date as text"],
  ["round(value, 2)", "Round to some decimals"],
  ["int_div(a, b)", "Division without the remainder"],
  ["today()", "The date of the run"],
  ["now()", "The date and time of the run"],
  ["add_days(date, 30)", "Later or earlier date"],
  ["add_months(date, 1)", "Later or earlier date"],
  ["start_of_month(date)", "First day of the same month"],
  ["days_between(from, to)", "Days from one date to another"],
  ['like(fields.name, "A*")', "Whether a text fits a pattern"],
  ["today().year", "Any date also has .month, .day, .quarter and .weekday"],
  ["if condition { a } else { b }", "One value or another"],
];

const GLOBALS: [string, string][] = [
  ["report_name", "report"],
  ["run_at", "report"],
  ["user", "name of who runs it, to print"],
  ["username", "who runs it, for conditions"],
  ["groups", "groups of who runs it"],
  ["page", "headers and footers only"],
  ["total_pages", "headers and footers only"],
];

/** Functions written in the report's own script. */
export function scriptFunctions(script: string): Suggestion[] {
  return [...script.matchAll(/^\s*fn\s+(\w+)\s*\(([^)]*)\)/gm)].map((m) => ({
    label: `${m[1]}(${m[2]?.trim()})`,
    detail: "report script",
  }));
}

export function useSuggestions(dataset: string | undefined): Suggestion[] {
  const report = useDesigner((s) => s.report);
  const fields = useDesigner((s) => (dataset ? s.fields[dataset] : undefined));
  const selection = useDesigner((s) => s.selection);
  const item = selection.items[0] ?? "";
  const table = selection.cell?.table ?? (findTable(report, item) ?? tableAround(report, item))?.name;
  const outer = (table && outerDataset(report, table)) ?? "";
  const around = useDesigner((s) => s.fields[outer]);
  return useMemo(
    () => [
      ...(fields ?? []).map((f) => ({ label: fieldRef(f.name), detail: "field" })),
      ...(around ?? []).map((f) => ({ label: fieldRef(f.name).replace(/^fields/, "outer"), detail: "field around" })),
      ...report.parameters.map((p) => ({ label: `params.${p.name}`, detail: "parameter" })),
      ...GLOBALS.map(([name, detail]) => ({ label: `globals.${name}`, detail })),
      ...scriptFunctions(report.script),
      ...FUNCTIONS.map(([label, detail]) => ({ label, detail })),
      ...groupNames(report).map((g) => ({ label: JSON.stringify(g), detail: "group" })),
    ],
    [report, fields, around],
  );
}

export interface ExpressionRequest {
  title: string;
  /** As stored: with a leading `=` unless `bare`. */
  value: string;
  /** Group and sort expressions are stored without the `=`. */
  bare?: boolean;
  dataset: string | undefined;
  /** Puts a new value into a report. Used to try it out as well as to keep it. */
  apply: (draft: Report, value: string) => void;
  onDone: (value: string) => void;
}

interface Props extends ExpressionRequest {
  onClose: () => void;
}

const key = (p: Problem) => JSON.stringify(p);

export function ExpressionDialog({ title, value, bare, dataset, apply, onDone, onClose }: Props) {
  const report = useDesigner((s) => s.report);
  // Fixed text opens as text in quotes, ready to be built on.
  const [start] = useState(() =>
    bare || value === "" ? value : value.startsWith("=") ? value.slice(1) : JSON.stringify(value),
  );
  const [code, setCode] = useState(start);
  const [problems, setProblems] = useState<Problem[]>([]);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const insert = useRef<(text: string) => void>(() => {});
  const suggestions = useSuggestions(dataset);
  const stored = bare || code.trim() === "" ? code.trim() : `=${code}`;

  const submit = async () => {
    setBusy(true);
    setError("");
    try {
      // Whatever is wrong only with the new value was caused by it.
      const check = (r: Report) => api.post<Problem[]>("/draft/check", r);
      const without = produce(report, (draft) => apply(draft, bare ? "1" : ""));
      const [now, before] = await Promise.all([
        check(produce(report, (draft) => apply(draft, stored))),
        check(without),
      ]);
      const known = new Set(before.map(key));
      const found = now.filter((p) => !known.has(key(p)));
      setProblems(found);
      if (found.length === 0) {
        onDone(stored);
        onClose();
      }
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const groups: [string, Suggestion[]][] = [
    ["Fields", suggestions.filter((s) => s.detail === "field")],
    ["Fields around the table", suggestions.filter((s) => s.detail === "field around")],
    ["Parameters", suggestions.filter((s) => s.detail === "parameter")],
    ["Report", suggestions.filter((s) => s.label.startsWith("globals."))],
    ["Groups", suggestions.filter((s) => s.detail === "group")],
    ["Report script", suggestions.filter((s) => s.detail === "report script")],
    ["Functions", FUNCTIONS.map(([label, detail]) => ({ label, detail }))],
  ];
  return (
    <Dialog
      title={title}
      size="large"
      onClose={onClose}
      dirty={code !== start}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button kind="primary" onClick={() => void submit()} disabled={busy}>
            Use expression
          </Button>
        </>
      }
    >
      <div className="expression">
        <div className="stack tight">
          <CodeEditor
            value={code}
            onChange={setCode}
            language="script"
            label="Expression"
            suggestions={suggestions}
            problems={problems}
            autoFocus
            onReady={(fn) => (insert.current = fn)}
          />
          <div aria-live="polite">
            {(problems.length > 0 || error) && (
              <p className="error-note">
                {error || problems.map((p) => problemText({ ...p, component: "" })).join("\n")}
              </p>
            )}
          </div>
        </div>
        <div className="snippets" role="group" aria-label="Insert into the expression">
          {groups.map(
            ([name, list]) =>
              list.length > 0 && (
                <details key={name} open={name !== "Functions" || !dataset}>
                  <summary>{name}</summary>
                  {list.map((s) => (
                    <button key={s.label} type="button" title={s.detail} onClick={() => insert.current(s.label)}>
                      {s.label}
                    </button>
                  ))}
                </details>
              ),
          )}
        </div>
      </div>
    </Dialog>
  );
}
