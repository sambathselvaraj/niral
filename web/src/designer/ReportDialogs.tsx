import { produce } from "immer";
import { useRef, useState } from "react";
import { api, errorText, problemText } from "../api";
import { canWriteCode, useUser } from "../session";
import type { Dataset, Member, Parameter, Problem, Sample } from "../types";
import { Button, Checkbox, Dialog, Field, Select, TextField } from "../ui";
import { CodeEditor } from "../ui/CodeEditor";
import { TYPE_OPTIONS } from "./actions";
import { DatasetEditor, newParameter, newSource } from "./DatasetEditor";
import { ChartWizard } from "./ChartWizard";
import { closeDialog, type DialogRequest, useDialog } from "./dialogs";
import { ExpressionDialog } from "./ExpressionDialog";
import {
  addGroup,
  findItem,
  findTable,
  fitTables,
  groupNames,
  groupsOf,
  heading,
  memberAt,
  renameDataset,
  uniqueGroupName,
} from "./model";
import { edit, loadFields, useDesigner } from "./store";
import { renameInFilters } from "./tables";
import { TableWizard } from "./TableWizard";

/** Whichever dialog was asked for. */
export function ReportDialogs() {
  const request = useDialog((s) => s.request);
  switch (request?.open) {
    case "expression":
      return <ExpressionDialog {...request} onClose={closeDialog} />;
    case "table":
      return <TableWizard request={request} onClose={closeDialog} />;
    case "chart":
      return <ChartWizard request={request} onClose={closeDialog} />;
    case "dataset":
      return <DatasetDialog name={request.name} />;
    case "parameter":
      return <ParameterDialog name={request.name} />;
    case "script":
      return <ScriptDialog />;
    case "group":
      return <GroupDialog {...request} />;
    default:
      return null;
  }
}

function DatasetDialog({ name }: { name: string | null }) {
  const report = useDesigner((s) => s.report);
  const { id, folderId, values: earlier } = useDesigner.getState();
  const user = useUser();
  const canCode = canWriteCode(user);
  const [start] = useState<Dataset>(
    () =>
      report.datasets.find((d) => d.name === name) ?? {
        name: "",
        source: newSource(canCode ? "tables" : "shared"),
        column_types: [],
        transform: null,
      },
  );
  const [dataset, setDataset] = useState(start);
  const [added, setAdded] = useState<Parameter[]>([]);
  const [values, setValues] = useState(earlier);
  const title = name === null ? "Add a dataset" : `Dataset ${name}`;
  const trimmed = dataset.name.trim();
  const taken =
    trimmed !== name && (report.datasets.some((d) => d.name === trimmed) || groupNames(report).includes(trimmed));

  const load = (now: Dataset) => {
    const definition = produce(report, (draft) => {
      const at = draft.datasets.findIndex((d) => d.name === name);
      const named = { ...now, name: trimmed || "Dataset" };
      if (at < 0) draft.datasets.push(named);
      else draft.datasets[at] = named;
      draft.parameters.push(...added);
    });
    const known = definition.parameters.filter((p) => p.name in values);
    const params = Object.fromEntries(known.map((p) => [p.name, values[p.name]]));
    const body = { report_id: id, definition, dataset: trimmed || "Dataset", params };
    return api.post<Sample>("/draft/data", body);
  };

  const keep = () => {
    if (!trimmed || taken) return;
    edit((draft) => {
      if (name === null) draft.datasets.push({ ...dataset, name: trimmed });
      else {
        renameDataset(draft, name, trimmed);
        const at = draft.datasets.findIndex((d) => d.name === trimmed);
        draft.datasets[at] = { ...dataset, name: trimmed };
      }
      for (const p of added) if (!draft.parameters.some((o) => o.name === p.name)) draft.parameters.push(p);
    });
    useDesigner.setState({ values });
    void loadFields(trimmed);
    closeDialog();
  };

  return (
    <Dialog
      title={title}
      size="large"
      onClose={closeDialog}
      onSubmit={keep}
      dirty={dataset !== start}
      footer={
        <>
          <Button onClick={closeDialog}>Cancel</Button>
          <Button type="submit" kind="primary" disabled={!trimmed || taken}>
            {name === null ? "Add dataset" : "Keep changes"}
          </Button>
        </>
      }
    >
      <DatasetEditor
        value={dataset}
        onChange={setDataset}
        folderId={folderId}
        shared={false}
        canCode={canCode}
        known={report.parameters}
        added={added}
        onAdded={setAdded}
        values={values}
        onValues={setValues}
        load={load}
      />
      {taken && <p className="error-note">Another dataset or group already has this name.</p>}
    </Dialog>
  );
}

function DatasetSelect({ value, onChange }: { value: string; onChange: (dataset: string) => void }) {
  const datasets = useDesigner((s) => s.report.datasets);
  return (
    <Field label="Dataset">
      {(ids) => (
        <Select {...ids} value={value} options={datasets.map((d) => [d.name, d.name] as const)} onChange={onChange} />
      )}
    </Field>
  );
}

interface ColumnProps {
  label: string;
  dataset: string;
  value: string;
  onChange: (column: string) => void;
}

function ColumnSelect({ label, dataset, value, onChange }: ColumnProps) {
  const columns = useDesigner((s) => s.fields[dataset]) ?? [];
  return (
    <Field label={label}>
      {(ids) => (
        <select {...ids} required value={value} onChange={(e) => onChange(e.target.value)}>
          <option value="">Choose…</option>
          {/* A dataset that needs other parameters may not have shown its columns yet. */}
          {value && !columns.some((c) => c.name === value) && <option>{value}</option>}
          {columns.map((c) => (
            <option key={c.name}>{c.name}</option>
          ))}
        </select>
      )}
    </Field>
  );
}

function ParameterDialog({ name }: { name: string | null }) {
  const report = useDesigner((s) => s.report);
  const [start] = useState(() => report.parameters.find((p) => p.name === name) ?? newParameter(""));
  const [p, setP] = useState(start);
  const set = (changes: Partial<Parameter>) => setP({ ...p, ...changes });
  const [listText, setListText] = useState(() =>
    p.options?.from === "list"
      ? p.options.items.map((i) => (i.label === String(i.value) ? i.label : `${i.value} = ${i.label}`)).join("\n")
      : "",
  );
  const valid = /^[A-Za-z_]\w*$/.test(p.name);
  const taken = p.name !== name && report.parameters.some((o) => o.name === p.name);
  const { options } = p;
  const from = p.default_from;
  const defaultText = Array.isArray(p.default) ? p.default.join(", ") : p.default === null ? "" : String(p.default);

  const keep = () => {
    if (!valid || taken) return;
    const items = listText
      .split("\n")
      .filter((line) => line.trim())
      .map((line) => {
        const [value = "", ...label] = line.split("=").map((s) => s.trim());
        return { value, label: label.join("=") || value };
      });
    const next: Parameter = options?.from === "list" ? { ...p, options: { from: "list", items } } : { ...p };
    if (!next.hidden) delete next.hidden;
    edit((draft) => {
      const at = draft.parameters.findIndex((o) => o.name === name);
      if (at < 0) draft.parameters.push(next);
      else draft.parameters[at] = next;
      if (name !== null) renameInFilters(draft, name, next.name);
    });
    closeDialog();
  };

  return (
    <Dialog
      title={name === null ? "Add a parameter" : `Parameter ${name}`}
      onClose={closeDialog}
      onSubmit={keep}
      dirty={p !== start}
      footer={
        <>
          <Button onClick={closeDialog}>Cancel</Button>
          <Button type="submit" kind="primary" disabled={!valid || taken}>
            {name === null ? "Add parameter" : "Keep changes"}
          </Button>
        </>
      }
    >
      <div className="columns">
        <TextField
          label="Name"
          hint="Used as params.name, and as :name in queries"
          value={p.name}
          onChange={(v) => set({ name: v.trim() })}
          required
          pattern="[A-Za-z_][A-Za-z0-9_]*"
          spellCheck={false}
        />
        <TextField
          label="Question"
          hint="Shown to the person running it"
          value={p.label}
          onChange={(label) => set({ label })}
        />
      </div>
      {p.name && !valid && <p className="error-note">Use only letters, digits and _, and start with a letter.</p>}
      {taken && <p className="error-note">Another parameter already has this name.</p>}
      <div className="columns">
        <Field label="Type">
          {(ids) => <Select {...ids} value={p.type} options={TYPE_OPTIONS} onChange={(type) => set({ type })} />}
        </Field>
        <Field label="Start with">
          {(ids) => (
            <Select
              {...ids}
              value={from ? "dataset" : ""}
              options={[
                ["", "A value or an expression"],
                ["dataset", p.multi ? "All values of a dataset" : "The first value of a dataset"],
              ]}
              onChange={(kind) => {
                // Most often it is the dataset with the choices.
                const like = options?.from === "dataset" ? options : null;
                const dataset = like?.dataset ?? report.datasets[0]?.name ?? "";
                setP(
                  produce(p, (draft) => {
                    draft.default = null;
                    if (kind === "dataset") draft.default_from = { dataset, value: like?.value ?? "" };
                    else delete draft.default_from;
                  }),
                );
              }}
            />
          )}
        </Field>
      </div>
      {from ? (
        <div className="columns">
          <DatasetSelect
            value={from.dataset}
            onChange={(dataset) => set({ default_from: { dataset, value: "" } })}
          />
          <ColumnSelect
            label="Field"
            dataset={from.dataset}
            value={from.value}
            onChange={(value) => set({ default_from: { ...from, value } })}
          />
        </div>
      ) : (
        <TextField
          label="Value to start with"
          hint={p.multi ? "Separate several with commas" : "A value, or an expression such as =today()"}
          value={defaultText}
          onChange={(text) => {
            if (p.multi && !text.startsWith("=")) {
              set({ default: text ? text.split(",").map((s) => s.trim()) : null });
            } else set({ default: text || null });
          }}
        />
      )}
      <Checkbox label="A value is needed" checked={p.required} onChange={(required) => set({ required })} />
      <Checkbox
        label="Several values can be given"
        checked={p.multi}
        onChange={(multi) => set({ multi, default: null })}
      />
      <Field label="Choices">
        {(ids) => (
          <Select
            {...ids}
            value={options?.from ?? ""}
            options={[
              ["", "Any value"],
              ["list", "A fixed list"],
              ["dataset", "Values from a dataset"],
            ]}
            onChange={(from) =>
              set({
                options:
                  from === "list"
                    ? { from, items: [] }
                    : from === "dataset"
                      ? { from, dataset: report.datasets[0]?.name ?? "", value: "", label: "" }
                      : null,
              })
            }
          />
        )}
      </Field>
      {options?.from === "list" && (
        <Field label="List" hint="One choice per line, as value or value = text to show">
          {(ids) => <textarea {...ids} rows={5} value={listText} onChange={(e) => setListText(e.target.value)} />}
        </Field>
      )}
      {options?.from === "dataset" && (
        <div className="columns">
          <DatasetSelect
            value={options.dataset}
            onChange={(dataset) => set({ options: { ...options, dataset, value: "", label: "" } })}
          />
          {(["value", "label"] as const).map((key) => (
            <ColumnSelect
              key={key}
              label={key === "value" ? "Value field" : "Field to show"}
              dataset={options.dataset}
              value={options[key]}
              onChange={(column) => set({ options: { ...options, [key]: column } })}
            />
          ))}
        </div>
      )}
      {(options?.from === "dataset" || p.default_from) && (
        <p className="hint">The dataset can use the parameters above this one in the list, such as a country for its cities.</p>
      )}
      <Checkbox
        label="Hide it from people who run the report"
        detail="It keeps the value to start with. Only people who can change the report can set another one, for example in a schedule."
        checked={p.hidden ?? false}
        onChange={(hidden) => set({ hidden })}
      />
    </Dialog>
  );
}

const SCRIPT_EXAMPLE = `// Call it from any expression: =net(fields.amount, params.rate)
fn net(amount, rate) {
    amount / (1 + rate)
}`;

function ScriptDialog() {
  const report = useDesigner((s) => s.report);
  const canCode = canWriteCode(useUser());
  const [code, setCode] = useState(report.script);
  const [problems, setProblems] = useState<Problem[]>([]);
  const [error, setError] = useState("");
  const latest = useRef(code);
  const keep = async () => {
    setError("");
    try {
      const found = await api.post<Problem[]>("/draft/check", { ...report, script: latest.current });
      // Expressions that miss a function are listed too, but only the script is fixed here.
      const own = found.filter((p) => /script/i.test(p.component));
      setProblems(own);
      if (own.length > 0) return;
      edit((draft) => {
        draft.script = latest.current.trim() ? latest.current : "";
      });
      closeDialog();
    } catch (e) {
      setError(errorText(e));
    }
  };
  return (
    <Dialog
      title="Report script"
      size="large"
      onClose={closeDialog}
      dirty={code !== report.script}
      footer={
        <>
          <Button onClick={closeDialog}>Cancel</Button>
          <Button kind="primary" onClick={() => void keep()} disabled={!canCode}>
            Keep changes
          </Button>
        </>
      }
    >
      <p className="muted">
        Functions written here can be used in every expression of this report. They only see the values passed to them.
      </p>
      {!canCode && <p className="error-note">Your account may not write code. Ask an administrator.</p>}
      <div className="tall">
        <CodeEditor
          value={code}
          onChange={(text) => {
            latest.current = text;
            setCode(text);
          }}
          language="script"
          label="Report script"
          placeholder={SCRIPT_EXAMPLE}
          problems={problems}
          autoFocus
        />
      </div>
      <div aria-live="polite">
        {(problems.length > 0 || error) && (
          <p className="error-note">{error || problems.map(problemText).join("\n")}</p>
        )}
      </div>
    </Dialog>
  );
}

function GroupDialog({ table: name, axis, path }: Extract<DialogRequest, { open: "group" }>) {
  const report = useDesigner((s) => s.report);
  const table = findTable(report, name);
  const fields = useDesigner((s) => s.fields[table?.dataset ?? ""]) ?? [];
  const [field, setField] = useState(fields[0]?.name ?? "");
  const [header, setHeader] = useState<"none" | "row" | "column">(axis === "rows" ? "row" : "column");
  const [totalRow, setTotalRow] = useState(true);
  const around: Member | null = table && memberAt(groupsOf(table, axis), path);
  const add = () => {
    edit((draft) => {
      const item = findItem(draft, name)?.item;
      if (item?.type !== "tablix" || !field) return;
      const group = uniqueGroupName(draft, heading(field));
      addGroup(item, axis, path, { name: group, field, header, totalRow: axis === "rows" && totalRow });
      fitTables(draft, item);
    });
    closeDialog();
  };
  return (
    <Dialog
      title={axis === "rows" ? "Group rows" : "Group columns"}
      onClose={closeDialog}
      onSubmit={add}
      footer={
        <>
          <Button onClick={closeDialog}>Cancel</Button>
          <Button type="submit" kind="primary" disabled={!field}>
            Add group
          </Button>
        </>
      }
    >
      <p className="muted">
        {around?.group
          ? `The new group goes around "${around.group.name}".`
          : axis === "rows"
            ? "The row is repeated once for each different value."
            : "The column is repeated once for each different value."}
      </p>
      <Field label="One group for each">
        {(ids) => (
          <Select {...ids} value={field} options={fields.map((f) => [f.name, f.name] as const)} onChange={setField} />
        )}
      </Field>
      <Field label="Show the value">
        {(ids) => (
          <Select
            {...ids}
            value={header}
            options={
              axis === "rows"
                ? [
                    ["row", "In a heading row above the group"],
                    ["column", "In a column on the left"],
                    ["none", "Nowhere"],
                  ]
                : [
                    ["column", "In a heading above the columns"],
                    ["none", "Nowhere"],
                  ]
            }
            onChange={setHeader}
          />
        )}
      </Field>
      {axis === "rows" && (
        <Checkbox label="Add a row with totals below each group" checked={totalRow} onChange={setTotalRow} />
      )}
    </Dialog>
  );
}
