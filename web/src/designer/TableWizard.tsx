import { useEffect, useState } from "react";
import type { SampleColumn } from "../types";
import { tableOf } from "./chart";
import { findTable, guessMatch, matchFilter, mm, newMatrix, newTable, type TableKind } from "./model";
import { Button, Checkbox, Dialog, Field, Select } from "../ui";
import { addTable, type TableRequest, TYPE_NAMES } from "./actions";
import { loadFields, useDesigner } from "./store";

export const AGGREGATES = [
  ["sum", "Total"],
  ["avg", "Average"],
  ["count", "Count"],
  ["min", "Smallest"],
  ["max", "Largest"],
] as const;

/** Asks what a new table or matrix should show. */
export function TableWizard({ request, onClose }: { request: TableRequest; onClose: () => void }) {
  const report = useDesigner((s) => s.report);
  const around = findTable(report, tableOf(report, request.place) ?? "");
  const [dataset, setDataset] = useState(() => {
    // Inside a table, more about its rows is most likely in another dataset.
    const other = around && report.datasets.find((d) => d.name !== around.dataset);
    return request.dataset ?? (other || report.datasets[0])?.name ?? "";
  });
  const fields = useDesigner((s) => s.fields[dataset]);
  const error = useDesigner((s) => s.fieldErrors[dataset]);
  const [without, setWithout] = useState<string[]>([]);
  const [groupBy, setGroupBy] = useState("");
  const [totals, setTotals] = useState(true);
  const [row, setRow] = useState("");
  const [column, setColumn] = useState("");
  const [value, setValue] = useState("");
  const [aggregate, setAggregate] = useState<(typeof AGGREGATES)[number][0]>("sum");
  const matrix = request.kind === "matrix";

  const outer = around && around.dataset !== dataset ? around.dataset : "";
  const outerFields = useDesigner((s) => s.fields[outer]);

  useEffect(() => {
    if (dataset && !fields) void loadFields(dataset);
    if (outer && !outerFields) void loadFields(outer);
  }, [dataset, fields, outer, outerFields]);

  const all = fields ?? [];
  const numbers = all.filter((f) => f.type === "decimal" || f.type === "integer");
  const rowField = row || all[0]?.name || "";
  const columnField = column || all[1]?.name || "";
  const valueField = all.find((f) => f.name === value) ?? numbers.at(-1) ?? all.at(-1);
  const chosen = all.filter((f) => !without.includes(f.name) && f.name !== groupBy);

  const insert = () => {
    const { page } = report;
    const width = page.width - page.margin_left - page.margin_right - request.place.x;
    const names = (columns?: SampleColumn[]) => (columns ?? []).map((c) => c.name);
    const match = outer ? guessMatch(names(fields), names(outerFields), outer) : null;
    const inPlace = (table: TableKind) => ({ ...table, filter: match && matchFilter(match) });
    if (matrix && valueField) {
      const choices = { dataset, row: rowField, column: columnField, value: valueField, aggregate, totals };
      addTable((draft) => inPlace(newMatrix(draft, choices)), request.place);
    } else {
      const choices = { dataset, columns: chosen, groupBy: groupBy || null, totals };
      addTable((draft) => inPlace(newTable(draft, choices, Math.max(width, mm(40)))), request.place);
    }
    onClose();
  };

  const names = all.map((f) => [f.name, f.name] as const);
  return (
    <Dialog
      title={matrix ? "Insert a matrix" : "Insert a table"}
      onClose={onClose}
      onSubmit={insert}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" kind="primary" disabled={matrix && all.length < 2}>
            Insert
          </Button>
        </>
      }
    >
      {report.datasets.length === 0 ? (
        <p>
          This report has no data yet.{" "}
          {matrix ? "Add a dataset first." : "You can insert an empty table, or add a dataset first."}
        </p>
      ) : (
        <Field label="Dataset">
          {(ids) => (
            <Select
              {...ids}
              value={dataset}
              options={report.datasets.map((d) => [d.name, d.name] as const)}
              onChange={(name) => {
                setDataset(name);
                setWithout([]);
                setGroupBy("");
                setRow("");
                setColumn("");
                setValue("");
              }}
            />
          )}
        </Field>
      )}
      {around && (
        <p className="muted">
          {outer
            ? `The table shows the rows that belong to each row of ${around.name}. You can choose how they match afterwards.`
            : `The table shows the rows of the group around it in ${around.name}.`}
        </p>
      )}
      {error && <p className="error-note">The fields could not be loaded. {error}</p>}
      {!matrix && all.length > 0 && (
        <>
          <fieldset>
            <legend>Columns</legend>
            <div className="choices">
              {all.map((f) => (
                <Checkbox
                  key={f.name}
                  label={f.name}
                  detail={TYPE_NAMES[f.type]}
                  checked={!without.includes(f.name) && f.name !== groupBy}
                  disabled={f.name === groupBy}
                  onChange={(on) => setWithout(on ? without.filter((n) => n !== f.name) : [...without, f.name])}
                />
              ))}
            </div>
          </fieldset>
          <Field label="Group rows by">
            {(ids) => <Select {...ids} value={groupBy} options={[["", "No groups"], ...names]} onChange={setGroupBy} />}
          </Field>
        </>
      )}
      {matrix && all.length > 0 && (
        <div className="columns">
          <Field label="One row for each">
            {(ids) => <Select {...ids} value={rowField} options={names} onChange={setRow} />}
          </Field>
          <Field label="One column for each">
            {(ids) => <Select {...ids} value={columnField} options={names} onChange={setColumn} />}
          </Field>
          <Field label="Show">
            {(ids) => <Select {...ids} value={aggregate} options={AGGREGATES} onChange={setAggregate} />}
          </Field>
          <Field label="Of">
            {(ids) => <Select {...ids} value={valueField?.name ?? ""} options={names} onChange={setValue} />}
          </Field>
        </div>
      )}
      {all.length > 0 && <Checkbox label="Add totals" checked={totals} onChange={setTotals} />}
    </Dialog>
  );
}
