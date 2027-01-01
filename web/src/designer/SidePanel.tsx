import {
  ArrowUp,
  Barcode,
  ChartColumn,
  Database,
  FileText,
  Grid3x3,
  Image,
  Minus,
  Pencil,
  Plus,
  RefreshCw,
  Square,
  Table2,
  Trash2,
  Type,
} from "lucide-react";
import { useEffect } from "react";
import type { DataType } from "../types";
import { IconButton, Loading } from "../ui";
import {
  addComponent,
  dataPlace,
  type ChartRequest,
  dropPayload,
  freePlace,
  insertField,
  type TableRequest,
  TYPE_NAMES,
} from "./actions";
import { openDialog } from "./dialogs";
import { type Payload, startPayloadDrag } from "./drag";
import type { SimpleType } from "./model";
import { edit, loadFields, useDesigner } from "./store";

const COMPONENTS = [
  ["text", "Text", Type],
  ["table", "Table", Table2],
  ["matrix", "Matrix", Grid3x3],
  ["chart", "Chart", ChartColumn],
  ["image", "Image", Image],
  ["barcode", "Barcode", Barcode],
  ["rectangle", "Rectangle", Square],
  ["line", "Line", Minus],
  ["subreport", "Subreport", FileText],
] as const satisfies readonly (readonly [SimpleType | "table" | "matrix" | "chart", string, typeof Type])[];

const askTable = (request: TableRequest) => openDialog({ open: "table", ...request });
const askChart = (request: ChartRequest) => openDialog({ open: "chart", ...request });
const drop = (payload: Payload, x: number, y: number) =>
  dropPayload(payload, x, y, { table: askTable, chart: askChart });

const TYPE_MARKS: Record<DataType, string> = {
  text: "Abc",
  integer: "123",
  decimal: "1.2",
  boolean: "Y/N",
  date: "Day",
  date_time: "Time",
};

/** Everything that can be put on the page. Each entry can be dragged or clicked. */
export function SidePanel() {
  const datasets = useDesigner((s) => s.report.datasets);
  const parameters = useDesigner((s) => s.report.parameters);
  return (
    <aside className="side-panel" aria-label="Components and data">
      <section>
        <h2>Components</h2>
        <div className="palette">
          {COMPONENTS.map(([type, label, Icon]) => (
            <button
              key={type}
              type="button"
              onPointerDown={(e) => startPayloadDrag(e, { kind: "component", type, label }, drop)}
              onClick={() => {
                if (type === "table" || type === "matrix") askTable({ kind: type, place: dataPlace(freePlace()) });
                else if (type === "chart") askChart({ place: dataPlace(freePlace()) });
                else addComponent(type);
              }}
            >
              <Icon size={18} aria-hidden />
              {label}
            </button>
          ))}
        </div>
      </section>
      <section>
        <header>
          <h2>Data</h2>
          <IconButton label="Add a dataset" onClick={() => openDialog({ open: "dataset", name: null })}>
            <Plus size={16} aria-hidden />
          </IconButton>
        </header>
        {datasets.length === 0 && (
          <p className="muted">
            Add a dataset from a database, a file or typed-in rows. Then drag its fields onto the page.
          </p>
        )}
        {datasets.map((d) => (
          <DatasetFields key={d.name} name={d.name} hasSource={d.source !== null} />
        ))}
      </section>
      <section>
        <header>
          <h2>Parameters</h2>
          <IconButton label="Add a parameter" onClick={() => openDialog({ open: "parameter", name: null })}>
            <Plus size={16} aria-hidden />
          </IconButton>
        </header>
        {parameters.length === 0 && <p className="muted">Questions to answer before the report runs.</p>}
        <ul className="entries">
          {parameters.map((p, at) => (
            <li key={p.name}>
              <span className="grow">
                {p.name}
                {p.hidden && <span className="muted"> (hidden)</span>}
              </span>
              {parameters.length > 1 && (
                <IconButton
                  label={`Ask for ${p.name} earlier`}
                  disabled={at === 0}
                  onClick={() =>
                    edit((draft) => {
                      draft.parameters.splice(at - 1, 0, ...draft.parameters.splice(at, 1));
                    })
                  }
                >
                  <ArrowUp size={14} aria-hidden />
                </IconButton>
              )}
              <IconButton
                label={`Edit parameter ${p.name}`}
                onClick={() => openDialog({ open: "parameter", name: p.name })}
              >
                <Pencil size={14} aria-hidden />
              </IconButton>
              <IconButton
                label={`Delete parameter ${p.name}`}
                onClick={() =>
                  edit((draft) => {
                    draft.parameters = draft.parameters.filter((o) => o.name !== p.name);
                  })
                }
              >
                <Trash2 size={14} aria-hidden />
              </IconButton>
            </li>
          ))}
        </ul>
      </section>
    </aside>
  );
}

function DatasetFields({ name, hasSource }: { name: string; hasSource: boolean }) {
  const fields = useDesigner((s) => s.fields[name]);
  const error = useDesigner((s) => s.fieldErrors[name]);
  useEffect(() => {
    if (hasSource && !useDesigner.getState().fields[name]) void loadFields(name);
  }, [name, hasSource]);
  return (
    <div className="dataset" role="group" aria-label={`Dataset ${name}`}>
      <div className="dataset-head">
        <button
          type="button"
          className="grow"
          title="Drag onto the page for a table of this data"
          onPointerDown={(e) => startPayloadDrag(e, { kind: "dataset", dataset: name, label: name }, drop)}
          onClick={() => askTable({ kind: "table", place: dataPlace(freePlace()), dataset: name })}
        >
          <Database size={14} aria-hidden /> {name}
        </button>
        <IconButton label={`Load the fields of ${name} again`} onClick={() => void loadFields(name)}>
          <RefreshCw size={14} aria-hidden />
        </IconButton>
        <IconButton label={`Edit dataset ${name}`} onClick={() => openDialog({ open: "dataset", name })}>
          <Pencil size={14} aria-hidden />
        </IconButton>
        <IconButton
          label={`Delete dataset ${name}`}
          onClick={() =>
            edit((draft) => {
              draft.datasets = draft.datasets.filter((d) => d.name !== name);
            })
          }
        >
          <Trash2 size={14} aria-hidden />
        </IconButton>
      </div>
      {!fields && !error && hasSource && <Loading>Loading fields…</Loading>}
      {error && <p className="error-note">{error}</p>}
      <ul className="fields">
        {fields?.map((field) => (
          <li key={field.name}>
            <button
              type="button"
              title={`${TYPE_NAMES[field.type]}. Drag onto the page, or click to insert.`}
              onPointerDown={(e) =>
                startPayloadDrag(e, { kind: "field", dataset: name, field, label: field.name }, drop)
              }
              onClick={() => insertField(name, field)}
            >
              <span className="mark" aria-hidden>
                {TYPE_MARKS[field.type]}
              </span>
              {field.name}
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
