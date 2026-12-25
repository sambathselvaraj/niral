import { useEffect, useState } from "react";
import type { ChartForm } from "../types";
import { Button, Dialog, Field, Select } from "../ui";
import { type ChartRequest, insertChart } from "./actions";
import { canSplit, type ChartPlace, FORMS, isDate, newChart, type Period } from "./chart";
import { type CellRef, datasetAt, isNumber } from "./model";
import { loadFields, useDesigner } from "./store";
import { AGGREGATES } from "./TableWizard";

const PERIODS = [
  ["day", "Day"],
  ["month", "Month"],
  ["quarter", "Quarter"],
  ["year", "Year"],
] as const satisfies readonly (readonly [Period, string])[];

/** The table that a place on the page belongs to, if any. */
const tableOf = ({ cell, container }: ChartPlace) =>
  cell?.table ?? (container.startsWith("cell:") ? (JSON.parse(container.slice(5)) as CellRef).table : undefined);

/** Asks what a new chart should show. */
export function ChartWizard({ request, onClose }: { request: ChartRequest; onClose: () => void }) {
  const report = useDesigner((s) => s.report);
  // Inside a table, a chart covers the rows of the table's group.
  const { place } = request;
  const [dataset, setDataset] = useState(() => datasetAt(report, { table: tableOf(place) }) ?? "");
  const fields = useDesigner((s) => s.fields[dataset]);
  const error = useDesigner((s) => s.fieldErrors[dataset]);
  const [form, setForm] = useState<ChartForm>("column");
  const [category, setCategory] = useState("");
  const [period, setPeriod] = useState<Period>("month");
  const [aggregate, setAggregate] = useState<(typeof AGGREGATES)[number][0]>("sum");
  const [value, setValue] = useState("");
  const [split, setSplit] = useState("");

  useEffect(() => {
    if (dataset && !fields) void loadFields(dataset);
  }, [dataset, fields]);

  const all = fields ?? [];
  const numbers = all.filter((f) => isNumber(f.type));
  const categoryField = all.find((f) => f.name === category) ?? all.find((f) => !isNumber(f.type)) ?? all[0];
  const valueField = all.find((f) => f.name === value) ?? numbers.at(-1);
  // Without a number there is nothing to add up, but rows can always be counted.
  const how = valueField ? aggregate : "count";
  const names = all.map((f) => [f.name, f.name] as const);

  const insert = () => {
    if (!categoryField) return;
    const choices = { form, dataset, category: categoryField, period, aggregate: how, value: valueField };
    insertChart(newChart({ ...choices, split: split || null }), place);
    onClose();
  };

  return (
    <Dialog
      title="Insert a chart"
      onClose={onClose}
      onSubmit={insert}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" kind="primary" disabled={!categoryField}>
            Insert
          </Button>
        </>
      }
    >
      {report.datasets.length === 0 ? (
        <p>This report has no data yet. Add a dataset first.</p>
      ) : (
        <div className="columns">
          <Field label="Kind">{(ids) => <Select {...ids} value={form} options={FORMS} onChange={setForm} />}</Field>
          <Field label="Dataset">
            {(ids) => (
              <Select
                {...ids}
                value={dataset}
                options={report.datasets.map((d) => [d.name, d.name] as const)}
                onChange={(name) => {
                  setDataset(name);
                  setCategory("");
                  setValue("");
                  setSplit("");
                }}
              />
            )}
          </Field>
        </div>
      )}
      {error && <p className="error-note">The fields could not be loaded. {error}</p>}
      {categoryField && (
        <div className="columns">
          <Field label={form === "pie" ? "One slice for each" : "One category for each"}>
            {(ids) => <Select {...ids} value={categoryField.name} options={names} onChange={setCategory} />}
          </Field>
          {isDate(categoryField.type) && (
            <Field label="Dates by">
              {(ids) => <Select {...ids} value={period} options={PERIODS} onChange={setPeriod} />}
            </Field>
          )}
          <Field label="Show">
            {(ids) => (
              <Select
                {...ids}
                value={how}
                options={valueField ? AGGREGATES : AGGREGATES.filter(([a]) => a === "count")}
                onChange={setAggregate}
              />
            )}
          </Field>
          {how !== "count" && valueField && (
            <Field label="Of">
              {(ids) => (
                <Select
                  {...ids}
                  value={valueField.name}
                  options={numbers.map((f) => [f.name, f.name] as const)}
                  onChange={setValue}
                />
              )}
            </Field>
          )}
          {canSplit(form) && (
            <Field label="One color for each">
              {(ids) => <Select {...ids} value={split} options={[["", "Same color"], ...names]} onChange={setSplit} />}
            </Field>
          )}
        </div>
      )}
    </Dialog>
  );
}
