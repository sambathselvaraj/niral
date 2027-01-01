import { Plus, Trash2 } from "lucide-react";
import type { Chart, Item, Legend, Report } from "../types";
import { Button, DraftInput, IconButton, Select } from "../ui";
import {
  canSplit,
  canStack,
  CHART_COLORS,
  type ChartKind,
  FORMS,
  keepOrder,
  type Order,
  orderOf,
  setForm,
  setOrder,
} from "./chart";
import { Color, ExpressionButton, ExpressionText, Prop, TopControl } from "./controls";
import { datasetAt, findItem } from "./model";
import { edit, useDesigner } from "./store";

const ORDERS: [Order, string][] = [
  ["data", "As in the data"],
  ["name", "By category"],
  ["largest", "Largest first"],
  ["smallest", "Smallest first"],
];

const LEGENDS: [Legend, string][] = [
  ["bottom", "Below"],
  ["right", "On the right"],
  ["none", "Hidden"],
];

const FORMATS: [string, string][] = [
  ["", "Automatic"],
  ["N0", "1,234"],
  ["N2", "1,234.56"],
  ["C0", "Currency, whole"],
  ["C2", "Currency"],
  ["P0", "Percent"],
];

const DATE_FORMATS: [string, string][] = [
  ["", "Automatic"],
  ["MMM yyyy", "Jan 2026"],
  ["MMM", "Jan"],
  ["d", "Short date"],
  ["N0", "1,234"],
];

/** Everything about a chart except its place on the page. */
export function ChartProperties({ item }: { item: Item & ChartKind }) {
  const report = useDesigner((s) => s.report);
  const change = (fn: (c: Chart) => void) => (draft: Report) => {
    const chart = findItem(draft, item.name)?.item;
    if (chart?.type === "chart") fn(chart);
  };
  const set = (fn: (c: Chart) => void) => edit(change(fn));
  // The setters work on a trial report as well as on the real one.
  const bare = (label: string, value: string, fn: (c: Chart, value: string) => void, placeholder?: string) => {
    const apply = (draft: Report, v: string) => change((c) => fn(c, v.trim().replace(/^=/, "")))(draft);
    const done = (v: string) => edit((draft) => apply(draft, v));
    return (
      <Prop key={label} label={label}>
        {(id) => (
          <>
            <DraftInput id={id} value={value} placeholder={placeholder} spellCheck={false} onCommit={done} />
            <ExpressionButton label={label} bare value={value} dataset={item.dataset} apply={apply} onChange={done} />
          </>
        )}
      </Prop>
    );
  };
  const format = (
    label: string,
    value: string | null,
    options: [string, string][],
    fn: (c: Chart, f: string | null) => void,
  ) => {
    const known = options.some(([f]) => f === (value ?? ""));
    return (
      <Prop label={label}>
        {(id) => (
          <>
            <Select
              id={id}
              value={known ? (value ?? "") : "custom"}
              options={known ? options : [...options, ["custom", "Custom"]]}
              onChange={(f) => f !== "custom" && set((c) => fn(c, f || null))}
            />
            <DraftInput
              aria-label={`${label}, code`}
              title="For example N2, C0, P1, d or MMM yyyy"
              className="short"
              value={value ?? ""}
              onCommit={(f) => set((c) => fn(c, f.trim() || null))}
            />
          </>
        )}
      </Prop>
    );
  };
  const tick = (label: string, value: boolean, fn: (c: Chart, on: boolean) => void) => (
    <Prop label={label}>
      {(id) => <input id={id} type="checkbox" checked={value} onChange={(e) => set((c) => fn(c, e.target.checked))} />}
    </Prop>
  );
  const order = orderOf(item);
  const many = item.values.length > 1;
  const setTitle = (draft: Report, v: string) => change((c) => (c.title = v))(draft);
  const next = CHART_COLORS[item.colors.length];

  return (
    <>
      <h3>Chart</h3>
      <Prop label="Kind">
        {(id) => <Select id={id} value={item.form} options={FORMS} onChange={(f) => set((c) => setForm(c, f))} />}
      </Prop>
      <ExpressionText
        label="Title"
        value={item.title}
        placeholder="None"
        // A title is written for the place around the chart, not for one of its categories.
        dataset={datasetAt(report, { item: item.name })}
        apply={setTitle}
        onChange={(v) => edit((draft) => setTitle(draft, v))}
      />
      <Prop label="Dataset">
        {(id) => (
          <Select
            id={id}
            value={item.dataset}
            options={[
              ...(report.datasets.some((d) => d.name === item.dataset)
                ? []
                : [[item.dataset, item.dataset || "Choose…"] as const]),
              ...report.datasets.map((d) => [d.name, d.name] as const),
            ]}
            onChange={(name) => set((c) => (c.dataset = name))}
          />
        )}
      </Prop>
      {bare("Only rows where", item.filter ?? "", (c, v) => (c.filter = v || null), "All rows")}

      <h3>{item.form === "pie" ? "Slices" : "Categories"}</h3>
      {bare("One for each", item.category, (c, v) => v && keepOrder(c, () => (c.category = v)))}
      {format("Printed as", item.category_format, DATE_FORMATS, (c, f) => (c.category_format = f))}
      <Prop label="Order">
        {(id) => (
          <Select
            id={id}
            value={order}
            options={order === "custom" ? [...ORDERS, ["custom", "Custom"]] : ORDERS}
            onChange={(o) => set((c) => setOrder(c, o))}
          />
        )}
      </Prop>
      {bare("Only those where", item.category_filter ?? "", (c, v) => (c.category_filter = v || null), "All")}
      <TopControl
        label="Keep"
        value={item.top}
        first={item.values[0]?.value ?? "count()"}
        dataset={item.dataset}
        change={(to) => change((c) => (c.top = to(c.top)))}
      />

      <h3>Values</h3>
      {item.values.map((v, i) => (
        // Values have no identity of their own besides their place.
        <div key={i} className="chart-value">
          {bare(
            many ? `Value ${i + 1}` : "Value",
            v.value,
            (c, text) => text && keepOrder(c, () => c.values[i] && (c.values[i].value = text)),
          )}
          {many && (
            <Prop label="Name">
              {(id) => (
                <>
                  <DraftInput
                    id={id}
                    value={v.label}
                    onCommit={(text) => set((c) => c.values[i] && (c.values[i].label = text))}
                  />
                  <IconButton
                    label={`Delete value ${i + 1}`}
                    onClick={() => set((c) => keepOrder(c, () => c.values.splice(i, 1)))}
                  >
                    <Trash2 size={14} aria-hidden />
                  </IconButton>
                </>
              )}
            </Prop>
          )}
        </div>
      ))}
      {canSplit(item.form) && !item.series && item.values.length < CHART_COLORS.length && (
        <div>
          <Button
            kind="quiet"
            icon={<Plus size={14} aria-hidden />}
            onClick={() => set((c) => c.values.push({ value: "count()", label: `Value ${c.values.length + 1}` }))}
          >
            Add a value
          </Button>
        </div>
      )}
      {canSplit(item.form) &&
        !many &&
        bare("One color for each", item.series ?? "", (c, v) => (c.series = v || null), "Same color")}
      {format("Format", item.format, FORMATS, (c, f) => (c.format = f))}

      <h3>Look</h3>
      {canStack(item.form) && (many || item.series) && tick("Stacked", item.stacked, (c, on) => (c.stacked = on))}
      {tick("Show values", item.show_values, (c, on) => (c.show_values = on))}
      {(many || item.series || item.form === "pie") && (
        <Prop label="Legend">
          {(id) => (
            <Select id={id} value={item.legend} options={LEGENDS} onChange={(l) => set((c) => (c.legend = l))} />
          )}
        </Prop>
      )}
      {(item.series || item.form === "pie") && (
        <Prop label="The rest is">
          {(id) => (
            <DraftInput
              id={id}
              value={item.other_label}
              onCommit={(v) => set((c) => (c.other_label = v.trim() || "Other"))}
            />
          )}
        </Prop>
      )}
      <Prop label="Text size">
        {(id) => (
          <>
            <DraftInput
              id={id}
              inputMode="decimal"
              value={String(item.text_size)}
              onCommit={(v) => set((c) => (c.text_size = Math.min(72, Math.max(4, Number(v.replace(",", ".")) || 8))))}
            />
            <span className="unit">pt</span>
          </>
        )}
      </Prop>
      {item.colors.map((color, i) => {
        const apply = (draft: Report, v: string) => change((c) => (c.colors[i] = v))(draft);
        return (
          <ColorRow
            key={i}
            index={i}
            color={color}
            last={i === item.colors.length - 1}
            change={apply}
            remove={() => set((c) => c.colors.pop())}
          />
        );
      })}
      {next && (
        <div>
          <Button kind="quiet" icon={<Plus size={14} aria-hidden />} onClick={() => set((c) => c.colors.push(next))}>
            {item.colors.length ? "Change the next color" : "Change the colors"}
          </Button>
        </div>
      )}
      <Prop label="If empty, show">
        {(id) => (
          <DraftInput
            id={id}
            value={item.no_rows_text ?? ""}
            placeholder="Nothing"
            onCommit={(v) => set((c) => (c.no_rows_text = v || null))}
          />
        )}
      </Prop>
    </>
  );
}

function ColorRow({
  index,
  color,
  last,
  change,
  remove,
}: {
  index: number;
  color: string;
  last: boolean;
  change: (draft: Report, color: string) => void;
  remove: () => void;
}) {
  const label = `Color ${index + 1}`;
  return (
    <Color
      label={label}
      value={color}
      plain
      optional={last}
      dataset={undefined}
      apply={change}
      onChange={(v) => (v ? edit((draft) => change(draft, v)) : remove())}
    />
  );
}
