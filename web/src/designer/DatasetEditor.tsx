import { useQuery } from "@tanstack/react-query";
import { Play, Plus, Trash2 } from "lucide-react";
import { type ClipboardEvent, useEffect, useRef, useState } from "react";
import { api } from "../api";
import { ParamInput, type Values } from "../run/ParamForm";
import type { ConnectionEntry, Dataset, DataType, JsonValue, Parameter, Sample, Source } from "../types";
import { Button, ErrorNote, Field, IconButton, Select, TextField } from "../ui";
import { CodeEditor } from "../ui/CodeEditor";
import { TYPE_OPTIONS } from "./actions";
import { ContentPicker } from "./ContentPicker";
import { heading } from "./model";
import { TableBuilder } from "./TableBuilder";
import { newQuery, parametersOf } from "./tables";

type SourceType = Source["type"];

const KINDS = [
  ["shared", "Shared dataset"],
  ["tables", "Database tables"],
  ["query", "Database query (SQL)"],
  ["file", "File"],
  ["manual", "Typed in by hand"],
] as const satisfies readonly (readonly [SourceType, string])[];

export function newSource(type: SourceType): Source {
  switch (type) {
    case "shared":
      return { type, id: "" };
    case "tables":
      return newQuery();
    case "query":
      return { type, connection: "", sql: "" };
    case "file":
      return { type, id: "", sheet: null, path: null };
    case "manual":
      return {
        type,
        columns: [
          { name: "name", type: "text" },
          { name: "amount", type: "decimal" },
        ],
        rows: [[null, null]],
      };
  }
}

/** The `:names` in a query, leaving out strings, comments and `::` casts. */
export function queryNames(sql: string) {
  const bare = sql.replace(/'(?:[^']|'')*'|"[^"]*"|--[^\n]*|\/\*[\s\S]*?\*\/|\$(\w*)\$[\s\S]*?\$\1\$/g, " ");
  return [...new Set([...bare.matchAll(/(?<![:\w]):([A-Za-z_]\w*)/g)].map((m) => m[1] as string))];
}

export function newParameter(name: string, type: DataType = "text"): Parameter {
  return { name, label: heading(name), type, multi: false, required: true, default: null, options: null };
}

interface Props {
  value: Dataset;
  onChange: (value: Dataset) => void;
  folderId: string;
  /** Shared datasets cannot build on other shared datasets. */
  shared: boolean;
  canCode: boolean;
  /** Parameters that exist, and new ones this dataset needs. */
  known: Parameter[];
  added: Parameter[];
  onAdded: (parameters: Parameter[]) => void;
  values: Values;
  onValues: (values: Values) => void;
  /** Loads the first rows of the dataset as it is now. */
  load: (dataset: Dataset) => Promise<Sample>;
}

export function DatasetEditor(props: Props) {
  const { value, onChange, folderId, shared, canCode, known, added, onAdded, values, onValues, load } = props;
  const [sample, setSample] = useState<Sample | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const connections = useQuery({
    queryKey: ["connections"],
    queryFn: () => api.get<ConnectionEntry[]>("/connections"),
  });
  const { source } = value;
  const setSource = (changes: Partial<Source>) => onChange({ ...value, source: { ...source, ...changes } as Source });

  const sharedId = source?.type === "shared" ? source.id : "";
  const sharedNames = useQuery({
    queryKey: ["dataset-parameters", sharedId],
    enabled: sharedId !== "",
    queryFn: () => api.get<string[]>(`/datasets/${sharedId}/parameters`),
  });
  // Filters know what they compare with, so nobody has to choose a type for their parameters.
  const suited = source?.type === "tables" ? parametersOf(source) : null;
  const names =
    source?.type === "query"
      ? queryNames(source.sql)
      : (suited?.map((p) => p.name) ?? (sharedId ? (sharedNames.data ?? []) : []));
  const parameterOf = (name: string) =>
    known.find((p) => p.name === name) ??
    suited?.find((p) => p.name === name) ??
    added.find((p) => p.name === name) ??
    newParameter(name);

  const trial = async (dataset = value) => {
    setBusy(true);
    setError(null);
    try {
      setSample(await load(dataset));
    } catch (e) {
      setSample(null);
      setError(e);
    } finally {
      setBusy(false);
    }
  };

  // Parameters the query names but the report does not have yet are added along with it.
  const wanted = JSON.stringify(names.filter((n) => !known.some((p) => p.name === n)).map(parameterOf));
  const present = JSON.stringify(added);
  const sync = useRef(onAdded);
  useEffect(() => {
    sync.current = onAdded;
  });
  useEffect(() => {
    if (wanted !== present) sync.current(JSON.parse(wanted) as Parameter[]);
  }, [wanted, present]);

  // Someone who may not write queries can still see the one that is there.
  const kinds = KINDS.filter(
    ([k]) => k === source?.type || !((k === "shared" && shared) || (k === "query" && !canCode)),
  );
  const connection = source?.type === "query" ? source.connection : "";
  const dialect = connections.data?.find((c) => c.id === connection)?.kind ?? "postgres";
  return (
    <>
      <div className="columns">
        <TextField label="Name" value={value.name} onChange={(name) => onChange({ ...value, name })} required />
        <Field label="Where the data comes from">
          {(ids) => (
            <Select
              {...ids}
              value={(source?.type ?? "query") as SourceType}
              options={kinds}
              onChange={(type) => {
                onChange({ ...value, source: newSource(type), column_types: [] });
                setSample(null);
              }}
            />
          )}
        </Field>
      </div>

      {source?.type === "shared" && (
        <ContentPicker
          list="datasets"
          label="Shared dataset"
          folderId={folderId}
          value={source.id}
          onChange={(id, name) => onChange({ ...value, name: value.name || name, source: { type: "shared", id } })}
        />
      )}
      {source?.type === "tables" && (
        <TableBuilder
          value={source}
          onChange={(now) => {
            const [first] = now.tables;
            const name = value.name || (source.tables.length === 0 && first ? heading(first.name) : "");
            onChange({ ...value, name, source: now });
          }}
          connections={connections.data}
          parameters={known}
        />
      )}
      {source?.type === "query" && (
        <>
          <Field label="Connection">
            {(ids) => (
              <select {...ids} value={source.connection} onChange={(e) => setSource({ connection: e.target.value })}>
                <option value="">Choose…</option>
                {connections.data?.map((c) => (
                  <option key={c.id} value={c.id}>
                    {c.name}
                  </option>
                ))}
              </select>
            )}
          </Field>
          <CodeEditor
            value={source.sql}
            onChange={(sql) => setSource({ sql })}
            language={dialect}
            label="Query"
            suggestions={known.map((p) => ({ label: `:${p.name}`, detail: "parameter" }))}
            placeholder="SELECT … FROM … WHERE year = :year"
          />
          {!canCode && (
            <p className="error-note">
              Your account may not write queries. Choose database tables or a shared dataset instead.
            </p>
          )}
        </>
      )}
      {source?.type === "file" && (
        <>
          <ContentPicker
            list="files"
            label="File"
            folderId={folderId}
            kinds={["csv", "xlsx", "json"]}
            value={source.id}
            onChange={(id, name) =>
              onChange({
                ...value,
                name: value.name || name.replace(/\.\w+$/, ""),
                source: { ...source, id },
              })
            }
          />
          <div className="columns">
            <TextField
              label="Worksheet"
              hint="For Excel files. The first one if left empty."
              value={source.sheet ?? ""}
              onChange={(sheet) => setSource({ sheet: sheet || null })}
            />
            <TextField
              label="Path to the rows"
              hint="For JSON files, such as data.items."
              value={source.path ?? ""}
              onChange={(path) => setSource({ path: path || null })}
            />
          </div>
        </>
      )}
      {source?.type === "manual" && <ManualGrid source={source} onChange={setSource} />}

      {names.length > 0 && (
        <fieldset>
          <legend>Parameters of the query</legend>
          <p className="hint">These values are only for trying it out here.</p>
          <div className="columns">
            {names.map((name) => {
              const p = parameterOf(name);
              const isNew = !known.includes(p);
              return (
                <div key={name} className="row end trial-value">
                  <div className="grow">
                    <ParamInput
                      prompt={{ ...p, label: name, required: false, default: null, options: null }}
                      value={values[name] ?? null}
                      onChange={(v) => onValues({ ...values, [name]: v })}
                    />
                  </div>
                  {isNew && !suited && (
                    <Select
                      aria-label={`Type of ${name}`}
                      value={p.type}
                      options={TYPE_OPTIONS}
                      onChange={(type) => onAdded([...added.filter((a) => a.name !== name), { ...p, type }])}
                    />
                  )}
                </div>
              );
            })}
          </div>
        </fieldset>
      )}

      <details open={!!value.transform}>
        <summary>Change the rows with a script</summary>
        <div className="stack tight">
          <p className="hint">
            The script receives <code>rows</code> and must end with the rows to use, for example{" "}
            <code>rows.filter(|r| r.amount &gt; 0)</code>.
          </p>
          <CodeEditor
            value={value.transform ?? ""}
            onChange={(code) => onChange({ ...value, transform: code.trim() ? code : null })}
            language="script"
            label="Script that changes the rows"
            suggestions={[
              { label: "rows", detail: "the data" },
              ...(sample?.columns ?? []).map((c) => ({ label: `r.${c.name}`, detail: "field" })),
              ...known.map((p) => ({ label: `params.${p.name}`, detail: "parameter" })),
              { label: "globals.username", detail: "who runs the report" },
              { label: "globals.groups", detail: "groups of who runs the report" },
            ]}
          />
          {!canCode && <p className="hint">Changing this needs permission to write code.</p>}
        </div>
      </details>

      <div className="row">
        <Button onClick={() => void trial()} disabled={busy} icon={<Play size={14} aria-hidden />}>
          {busy ? "Loading…" : "Show the data"}
        </Button>
        <span role="status">
          {sample && `${sample.row_count.toLocaleString()} ${sample.row_count === 1 ? "row" : "rows"}`}
          {sample && sample.row_count > sample.rows.length && `, the first ${sample.rows.length} shown`}
        </span>
      </div>
      <ErrorNote error={error} />
      {sample && (
        <SampleGrid
          sample={sample}
          overrides={value.column_types}
          onType={(name, type) => {
            const others = value.column_types.filter((c) => c.name !== name);
            const next = { ...value, column_types: type ? [...others, { name, type }] : others };
            onChange(next);
            void trial(next);
          }}
        />
      )}
    </>
  );
}

function SampleGrid({
  sample,
  overrides,
  onType,
}: {
  sample: Sample;
  overrides: Dataset["column_types"];
  onType: (name: string, type: DataType | null) => void;
}) {
  return (
    <div className="data-grid" tabIndex={0} role="region" aria-label="Data">
      <table>
        <thead>
          <tr>
            {sample.columns.map((c) => (
              <th key={c.name} scope="col">
                <div>{c.name}</div>
                <Select
                  aria-label={`Type of ${c.name}`}
                  className="type"
                  value={overrides.some((o) => o.name === c.name) ? c.type : ""}
                  options={[
                    ["", `Automatic (${TYPE_OPTIONS.find(([t]) => t === c.type)?.[1].toLowerCase()})`],
                    ...TYPE_OPTIONS,
                  ]}
                  onChange={(type) => onType(c.name, type || null)}
                />
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {sample.rows.map((row, i) => (
            <tr key={i}>
              {row.map((v, c) => (
                <td key={c} className={v === null ? "null" : ""}>
                  {v === null ? "empty" : String(v)}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

type Manual = Extract<Source, { type: "manual" }>;

/** A small spreadsheet. Pasting cells copied from a real one fills the grid. */
function ManualGrid({ source, onChange }: { source: Manual; onChange: (s: Partial<Manual>) => void }) {
  const { columns, rows } = source;
  const setCell = (r: number, c: number, text: string) =>
    onChange({ rows: rows.map((row, i) => (i === r ? row.with(c, text === "" ? null : text) : row)) });
  const blank = (): JsonValue[] => columns.map(() => null);
  const paste = (e: ClipboardEvent, r: number, c: number) => {
    const text = e.clipboardData.getData("text/plain").replace(/\r?\n$/, "");
    if (!/[\t\n]/.test(text)) return;
    e.preventDefault();
    const pasted = text.split(/\r?\n/).map((line) => line.split("\t"));
    const next = rows.map((row) => [...row]);
    pasted.forEach((cells, i) => {
      const row = (next[r + i] ??= blank());
      cells.forEach((cell, k) => {
        if (c + k < columns.length) row[c + k] = cell === "" ? null : cell;
      });
    });
    onChange({ rows: next });
  };
  return (
    <div className="stack tight">
      <div className="data-grid editable">
        <table>
          <thead>
            <tr>
              <td className="row-number" />
              {columns.map((column, c) => (
                <th key={c} scope="col">
                  <div className="row">
                    <input
                      aria-label={`Name of column ${c + 1}`}
                      value={column.name}
                      onChange={(e) => onChange({ columns: columns.with(c, { ...column, name: e.target.value }) })}
                    />
                    <IconButton
                      label={`Delete column ${column.name}`}
                      disabled={columns.length === 1}
                      onClick={() =>
                        onChange({ columns: columns.toSpliced(c, 1), rows: rows.map((r) => r.toSpliced(c, 1)) })
                      }
                    >
                      <Trash2 size={14} aria-hidden />
                    </IconButton>
                  </div>
                  <Select
                    className="type"
                    aria-label={`Type of ${column.name}`}
                    value={column.type}
                    options={TYPE_OPTIONS}
                    onChange={(type) => onChange({ columns: columns.with(c, { ...column, type }) })}
                  />
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.map((row, r) => (
              <tr key={r}>
                <th scope="row" className="row-number">
                  {r + 1}
                </th>
                {columns.map((column, c) => (
                  <td key={c}>
                    <input
                      aria-label={`${column.name}, row ${r + 1}`}
                      value={row[c] === null || row[c] === undefined ? "" : String(row[c])}
                      onChange={(e) => setCell(r, c, e.target.value)}
                      onPaste={(e) => paste(e, r, c)}
                    />
                  </td>
                ))}
                <td>
                  <IconButton label={`Delete row ${r + 1}`} onClick={() => onChange({ rows: rows.toSpliced(r, 1) })}>
                    <Trash2 size={14} aria-hidden />
                  </IconButton>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <div className="row">
        <Button onClick={() => onChange({ rows: [...rows, blank()] })} icon={<Plus size={14} aria-hidden />}>
          Row
        </Button>
        <Button
          onClick={() => {
            let n = columns.length + 1;
            while (columns.some((c) => c.name === `column_${n}`)) n++;
            onChange({
              columns: [...columns, { name: `column_${n}`, type: "text" }],
              rows: rows.map((r) => [...r, null]),
            });
          }}
          icon={<Plus size={14} aria-hidden />}
        >
          Column
        </Button>
        <span className="hint">You can paste cells from a spreadsheet.</span>
      </div>
    </div>
  );
}
