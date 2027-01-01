import { useQuery } from "@tanstack/react-query";
import { ArrowDown, ArrowUp, Plus, Trash2, Upload } from "lucide-react";
import { useEffect, useRef } from "react";
import { api, errorText } from "../api";
import type { Contents, Item, ItemKind, Member, Report, SampleColumn, Style, Tablix } from "../types";
import { Button, Checkbox, DraftInput, IconButton, Select } from "../ui";
import { notify } from "../ui/announce";
import { ChartProperties } from "./ChartProperties";
import { BorderControl, Color, ExpressionButton, ExpressionText, Flag, FormatControl, Length, Prop, TopControl } from "./controls";
import { openDialog } from "./dialogs";
import {
  type Axis,
  type CellRef,
  datasetAt,
  deleteColumn,
  fieldRef,
  deleteRow,
  findItem,
  findTable,
  fitTables,
  getCell,
  groupNames,
  groupsOf,
  guessMatch,
  insertColumn,
  insertRow,
  isNumber,
  leafAt,
  type Match,
  matchFilter,
  memberAt,
  mm,
  newKind,
  outerDataset,
  readMatch,
  removeGroup,
  type SectionName,
  setSpan,
  type SimpleType,
  splitText,
  type TableKind,
} from "./model";
import { edit, editItem, loadFields, select, useDesigner } from "./store";
import { SubreportProperties } from "./Subreport";
import { TextParts } from "./TextParts";

export function Properties() {
  const selection = useDesigner((s) => s.selection);
  const report = useDesigner((s) => s.report);
  if (selection.cell) return <CellProperties at={selection.cell} />;
  if (selection.section) return <SectionProperties name={selection.section} />;
  if (selection.items.length > 1) {
    return (
      <div className="properties">
        <h2>{selection.items.length} components</h2>
        <p className="muted">Changes below apply to all of them.</p>
        <SharedProperties names={selection.items} report={report} />
      </div>
    );
  }
  const item = selection.items[0] ? findItem(report, selection.items[0])?.item : undefined;
  return item ? <ItemProperties item={item} /> : <ReportProperties />;
}

const PAPERS = {
  A4: [210, 297],
  A5: [148, 210],
  A3: [297, 420],
  Letter: [215.9, 279.4],
  Legal: [215.9, 355.6],
} as const;

const LANGUAGES = [
  ["en-US", "English (United States)"],
  ["en-GB", "English (United Kingdom)"],
  ["en-IN", "English (India)"],
  ["de-DE", "German"],
  ["fr-FR", "French"],
  ["es-ES", "Spanish"],
] as const;

function ReportProperties() {
  const { page, locale, script } = useDesigner((s) => s.report);
  const [short, long] = [Math.min(page.width, page.height), Math.max(page.width, page.height)];
  const paper = Object.entries(PAPERS).find(([, [w, h]]) => mm(w) === short && mm(h) === long)?.[0];
  const landscape = page.width > page.height;
  const setPaper = (name: string, wide: boolean) =>
    edit((r) => {
      const size = PAPERS[name as keyof typeof PAPERS] as readonly [number, number] | undefined;
      const [w, h] = size ? [mm(size[0]), mm(size[1])] : [short, long];
      [r.page.width, r.page.height] = wide ? [h, w] : [w, h];
    });
  const setLocale = (key: keyof typeof locale) => (value: string) =>
    edit((r) => {
      r.locale[key] = value;
    });
  return (
    <div className="properties">
      <h2>Report</h2>
      <h3>Page</h3>
      <Prop label="Paper">
        {(id) => (
          <Select
            id={id}
            value={paper ?? ""}
            options={[...Object.keys(PAPERS).map((p) => [p, p] as const), ...(paper ? [] : [["", "Custom"] as const])]}
            onChange={(name) => setPaper(name, landscape)}
          />
        )}
      </Prop>
      <Prop label="Direction">
        {(id) => (
          <Select
            id={id}
            value={landscape ? "landscape" : "portrait"}
            options={[
              ["portrait", "Portrait"],
              ["landscape", "Landscape"],
            ]}
            onChange={(d) => setPaper(paper ?? "", d === "landscape")}
          />
        )}
      </Prop>
      {(
        [
          ["Width", "width"],
          ["Height", "height"],
          ["Top margin", "margin_top"],
          ["Right margin", "margin_right"],
          ["Bottom margin", "margin_bottom"],
          ["Left margin", "margin_left"],
        ] as const
      ).map(([label, key]) => (
        <Length
          key={key}
          label={label}
          value={page[key]}
          onChange={(um) =>
            edit((r) => {
              r.page[key] = um;
            })
          }
        />
      ))}
      <h3>Numbers and dates</h3>
      <Prop label="Language">
        {(id) => (
          <Select id={id} value={locale.language as "en-US"} options={LANGUAGES} onChange={setLocale("language")} />
        )}
      </Prop>
      <Prop label="Currency">
        {(id) => (
          <DraftInput
            id={id}
            value={locale.currency}
            maxLength={3}
            onCommit={(c) => setLocale("currency")(c.toUpperCase())}
          />
        )}
      </Prop>
      <Prop label="Time zone">
        {(id) => (
          <>
            <DraftInput id={id} value={locale.time_zone} list={`${id}-zones`} onCommit={setLocale("time_zone")} />
            <datalist id={`${id}-zones`}>
              {Intl.supportedValuesOf("timeZone").map((z) => (
                <option key={z} value={z} />
              ))}
            </datalist>
          </>
        )}
      </Prop>
      <h3>Script</h3>
      <p className="muted">
        {script.trim()
          ? "Expressions can call the functions in this report's script."
          : "Write functions to use in any expression."}
      </p>
      <Button onClick={() => openDialog({ open: "script" })}>{script.trim() ? "Edit script" : "Write a script"}</Button>
    </div>
  );
}

const SECTION_NAMES = { page_header: "Page header", body: "Body", page_footer: "Page footer" };

function SectionProperties({ name }: { name: SectionName }) {
  const section = useDesigner((s) => s.report[name]);
  return (
    <div className="properties">
      <h2>{SECTION_NAMES[name]}</h2>
      {name !== "body" && (
        <Length
          label="Height"
          value={section.height}
          onChange={(um) =>
            edit((r) => {
              r[name].height = um;
            })
          }
        />
      )}
      <p className="muted">
        {name === "body"
          ? "The body fills the page between the page header and footer. It grows with its content and continues on as many pages as it needs."
          : "Printed on every page, always at this height."}
      </p>
    </div>
  );
}

function ItemProperties({ item }: { item: Item }) {
  const report = useDesigner((s) => s.report);
  const table = item.type === "tablix";
  const rename = (text: string) => {
    const name = text.trim();
    if (!name) return;
    if (findItem(report, name)) {
      notify(`Another component is already named "${name}".`, true);
      return;
    }
    editItem(item.name, (draft) => (draft.name = name));
    select({ items: [name] });
  };
  return (
    <div className="properties">
      <h2>{item.name}</h2>
      <Prop label="Name">{(id) => <DraftInput id={id} value={item.name} onCommit={rename} />}</Prop>
      <div className="pairs">
        {(
          [
            ["Left", "x"],
            ["Top", "y"],
            ["Width", "width"],
            ["Height", "height"],
          ] as const
        ).map(([label, key]) => (
          <Length
            key={key}
            label={label}
            value={item[key]}
            // The size of a table is the sum of its rows and columns.
            disabled={table && (key === "width" || key === "height")}
            onChange={(um) => editItem(item.name, (draft) => (draft[key] = um))}
          />
        ))}
      </div>
      <SharedProperties names={[item.name]} report={report} />
      {item.type === "tablix" && <TableProperties item={item} />}
      {item.type === "chart" && <ChartProperties item={item} />}
    </div>
  );
}

/** Properties that several components can be given at once. */
function SharedProperties({ names, report }: { names: string[]; report: Report }) {
  const items = names.map((n) => findItem(report, n)?.item).filter((i) => i !== undefined);
  const first = items[0];
  if (!first) return null;
  const same = items.every((i) => i.type === first.type);
  const all = (draft: Report, change: (item: Item) => void) => {
    for (const name of names) {
      const found = findItem(draft, name)?.item;
      if (found) change(found);
    }
  };
  const setVisible = (draft: Report, visible: boolean | string) => all(draft, (i) => (i.visible = visible));
  const dataset = datasetAt(report, { item: first.name });
  return (
    <>
      <Flag
        label="Visible"
        value={first.visible}
        dataset={dataset}
        apply={setVisible}
        onChange={(v) => edit((draft) => setVisible(draft, v))}
      />
      {/* Only scripts set this, but it has to be possible to turn it off once a report is back here. */}
      {first.new_page && (
        <Checkbox
          label="Starts a new page"
          checked
          onChange={() => edit((draft) => all(draft, (i) => delete i.new_page))}
        />
      )}
      {same && first.type !== "tablix" && first.type !== "chart" && (
        <KindProperties kind={first} dataset={dataset} change={(draft, fn) => all(draft, (i) => fn(i))} />
      )}
    </>
  );
}

interface KindProps {
  kind: ItemKind;
  dataset: string | undefined;
  /** Applies a change to every component being edited. */
  change: (draft: Report, fn: (kind: ItemKind) => void) => void;
}

function KindProperties({ kind, dataset, change }: KindProps) {
  // Each setter works on a trial report as well as on the real one.
  const text = (label: string, value: string, set: (k: ItemKind, value: string) => void) => {
    const apply = (draft: Report, v: string) => change(draft, (k) => set(k, v));
    return { label, value, dataset, apply, onChange: (v: string) => edit((draft) => apply(draft, v)) };
  };
  switch (kind.type) {
    case "text": {
      const { parts } = kind;
      if (parts?.length) {
        return (
          <>
            <TextParts kind={{ ...kind, parts }} dataset={dataset} change={change} />
            <StyleProperties style={kind.style} dataset={dataset} change={change} />
          </>
        );
      }
      return (
        <>
          <ExpressionText
            {...text("Text", kind.text, (k, v) => {
              if (k.type === "text") k.text = v;
            })}
          />
          <FormatControl
            value={kind.format}
            onChange={(format) => edit((draft) => change(draft, (k) => k.type === "text" && (k.format = format)))}
          />
          <div className="row">
            <Button onClick={() => edit((draft) => change(draft, (k) => k.type === "text" && splitText(k)))}>
              Mix several looks
            </Button>
          </div>
          <StyleProperties style={kind.style} dataset={dataset} change={change} />
        </>
      );
    }
    case "line":
      return (
        <>
          <Length
            label="Thickness"
            value={kind.thickness}
            min={10}
            onChange={(um) => edit((d) => change(d, (k) => k.type === "line" && (k.thickness = um)))}
          />
          <Color
            {...text("Color", kind.color, (k, v) => {
              if (k.type === "line") k.color = v || "#000000";
            })}
          />
        </>
      );
    case "rectangle":
      return (
        <>
          <Color
            {...text("Background", "", (k, v) => {
              if (k.type === "rectangle") k.background = v || null;
            })}
            value={kind.background}
            optional
          />
          <BorderControl
            value={kind.border}
            onChange={(fn) => edit((d) => change(d, (k) => k.type === "rectangle" && fn(k.border)))}
          />
        </>
      );
    case "image":
      return (
        <>
          <ImageChooser
            source={kind.source}
            onChange={(source) => edit((d) => change(d, (k) => k.type === "image" && (k.source = source)))}
          />
          <ExpressionText
            {...text("Source", kind.source, (k, v) => {
              if (k.type === "image") k.source = v;
            })}
          />
          <Prop label="Fit">
            {(id) => (
              <Select
                id={id}
                value={kind.fit}
                options={[
                  ["contain", "Keep proportions"],
                  ["stretch", "Stretch"],
                ]}
                onChange={(fit) => edit((d) => change(d, (k) => k.type === "image" && (k.fit = fit)))}
              />
            )}
          </Prop>
        </>
      );
    case "barcode":
      return (
        <>
          <ExpressionText
            {...text("Value", kind.value, (k, v) => {
              if (k.type === "barcode") k.value = v;
            })}
          />
          <Prop label="Kind">
            {(id) => (
              <Select
                id={id}
                value={kind.symbology}
                options={[
                  ["code128", "Code 128"],
                  ["code39", "Code 39"],
                  ["ean13", "EAN-13"],
                  ["qr", "QR code"],
                ]}
                onChange={(s) => edit((d) => change(d, (k) => k.type === "barcode" && (k.symbology = s)))}
              />
            )}
          </Prop>
        </>
      );
    case "subreport":
      return <SubreportProperties kind={kind} dataset={dataset} change={change} />;
    case "tablix":
    case "chart":
      // These have a panel of their own.
      return null;
  }
}

function StyleProperties({
  style,
  dataset,
  change,
}: {
  style: Style;
  dataset: string | undefined;
  change: KindProps["change"];
}) {
  const fonts = useQuery({ queryKey: ["fonts"], queryFn: () => api.get<string[]>("/fonts"), staleTime: Infinity });
  const apply = (draft: Report, fn: (s: Style) => void) => change(draft, (k) => k.type === "text" && fn(k.style));
  const set = (fn: (s: Style) => void) => edit((draft) => apply(draft, fn));
  const builtIn = [
    ["sans", "Sans"],
    ["serif", "Serif"],
    ["mono", "Fixed width"],
  ] as [string, string][];
  const others = (fonts.data ?? []).filter((f) => !/^Noto (Sans|Serif|Sans Mono)$/.test(f));
  const flag = (label: string, key: "bold" | "italic") => (
    <Flag
      label={label}
      value={style[key]}
      dataset={dataset}
      apply={(draft, v) => apply(draft, (s) => (s[key] = v))}
      onChange={(v) => set((s) => (s[key] = v))}
    />
  );
  const setSize = (s: Style, text: string) => {
    s.size = text.startsWith("=") ? text : Math.min(500, Math.max(1, Number(text.replace(",", ".")) || 9));
  };
  return (
    <>
      <h3>Text style</h3>
      <Prop label="Font">
        {(id) => (
          <Select
            id={id}
            value={style.font}
            options={[...builtIn, ...others.map((f) => [f, f] as [string, string])]}
            onChange={(font) => set((s) => (s.font = font))}
          />
        )}
      </Prop>
      <ExpressionText
        label="Size (pt)"
        value={String(style.size)}
        dataset={dataset}
        apply={(draft, v) => apply(draft, (s) => setSize(s, v))}
        onChange={(v) => set((s) => setSize(s, v))}
      />
      {flag("Bold", "bold")}
      {flag("Italic", "italic")}
      <Color
        label="Color"
        value={style.color}
        dataset={dataset}
        apply={(draft, v) => apply(draft, (s) => (s.color = v || "#000000"))}
        onChange={(v) => set((s) => (s.color = v || "#000000"))}
      />
      <Color
        label="Background"
        optional
        value={style.background}
        dataset={dataset}
        apply={(draft, v) => apply(draft, (s) => (s.background = v || null))}
        onChange={(v) => set((s) => (s.background = v || null))}
      />
      <Prop label="Align">
        {(id) => (
          <Select
            id={id}
            value={style.align}
            options={[
              ["auto", "Automatic"],
              ["left", "Left"],
              ["center", "Center"],
              ["right", "Right"],
              ["justify", "Justify"],
            ]}
            onChange={(align) => set((s) => (s.align = align))}
          />
        )}
      </Prop>
      <Prop label="Vertical">
        {(id) => (
          <Select
            id={id}
            value={style.valign}
            options={[
              ["top", "Top"],
              ["middle", "Middle"],
              ["bottom", "Bottom"],
            ]}
            onChange={(valign) => set((s) => (s.valign = valign))}
          />
        )}
      </Prop>
      <Length label="Padding" value={style.padding} onChange={(um) => set((s) => (s.padding = um))} />
      <BorderControl value={style.border} onChange={(fn) => set((s) => fn(s.border))} />
    </>
  );
}

function ImageChooser({ source, onChange }: { source: string; onChange: (id: string) => void }) {
  const folder = useDesigner((s) => s.folderId);
  const contents = useQuery({
    queryKey: ["folder", folder],
    queryFn: () => api.get<Contents>(`/folders/${folder}`),
  });
  const input = useRef<HTMLInputElement>(null);
  const images = contents.data?.files.filter((f) => f.kind === "image") ?? [];
  const elsewhere = source !== "" && !images.some((i) => i.id === source);
  const upload = async (file: File) => {
    try {
      const id = await api.upload(folder, file);
      await contents.refetch();
      onChange(id);
    } catch (e) {
      notify(errorText(e), true);
    }
  };
  return (
    <Prop label="Image">
      {(id) => (
        <>
          <select id={id} value={elsewhere ? "other" : source} onChange={(e) => onChange(e.target.value)}>
            <option value="">Choose…</option>
            {elsewhere && <option value="other">As written below</option>}
            {images.map((i) => (
              <option key={i.id} value={i.id}>
                {i.name}
              </option>
            ))}
          </select>
          <IconButton label="Upload an image" onClick={() => input.current?.click()}>
            <Upload size={14} aria-hidden />
          </IconButton>
          <input
            ref={input}
            type="file"
            hidden
            accept="image/png,image/jpeg"
            onChange={(e) => {
              const file = e.target.files?.[0];
              e.target.value = "";
              if (file) void upload(file);
            }}
          />
        </>
      )}
    </Prop>
  );
}

/** Ties the rows of a table to the row around it, which is of another dataset. */
function MatchControl({
  item,
  outer,
  onChange,
}: {
  item: Item & TableKind;
  outer: string;
  onChange: (filter: string) => void;
}) {
  const own = useDesigner((s) => s.fields[item.dataset]);
  const around = useDesigner((s) => s.fields[outer]);
  useEffect(() => {
    if (!own) void loadFields(item.dataset);
    if (!around) void loadFields(outer);
  }, [own, around, item.dataset, outer]);
  const match = readMatch(item.filter);
  if (item.filter && !match) return null;
  const field = (label: string, key: keyof Match, fields: SampleColumn[] | undefined, other: Match | null) => {
    const value = match?.[key] ?? "";
    const names = (fields ?? []).map((f) => f.name);
    const shown = value && !names.includes(value) ? [value, ...names] : names;
    return (
      <Prop label={label}>
        {(id) => (
          <Select
            id={id}
            value={value}
            options={[["", "Choose…"], ...shown.map((n) => [n, n] as const)]}
            onChange={(name) => onChange(name && other ? matchFilter({ ...other, [key]: name }) : "")}
          />
        )}
      </Prop>
    );
  };
  const guess = match ?? guessMatch((own ?? []).map((f) => f.name), (around ?? []).map((f) => f.name), outer);
  const first = own?.[0] && around?.[0] ? { inner: own[0].name, outer: around[0].name } : null;
  return (
    <fieldset className="group-box">
      <legend>Rows that belong together</legend>
      {field("Field here", "inner", own, guess ?? first)}
      {field(`Same in ${outer}`, "outer", around, guess ?? first)}
      {!match && <p className="muted">All rows are shown in every row around this table. Choose what they have in common.</p>}
    </fieldset>
  );
}

function TableProperties({ item }: { item: Item & TableKind }) {
  const report = useDesigner((s) => s.report);
  const outer = outerDataset(report, item.name);
  const change = (fn: (t: Tablix) => void) => (draft: Report) => {
    const table = findTable(draft, item.name);
    if (table) fn(table);
  };
  const setFilter = (v: string) => change((t) => (t.filter = v || null));
  const number = useNumber(item.dataset);
  return (
    <>
      <h3>Table</h3>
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
            onChange={(name) =>
              edit(
                change((t) => {
                  t.dataset = name;
                  if (readMatch(t.filter)) t.filter = null;
                }),
              )
            }
          />
        )}
      </Prop>
      {outer && <MatchControl item={item} outer={outer} onChange={(filter) => edit(setFilter(filter))} />}
      <Prop label="Only rows where">
        {(id) => (
          <>
            <DraftInput
              id={id}
              value={item.filter ?? ""}
              placeholder="All rows"
              spellCheck={false}
              onCommit={(v) => edit(setFilter(v.trim()))}
            />
            <ExpressionButton
              label="Only rows where"
              bare
              value={item.filter ?? ""}
              dataset={item.dataset}
              apply={(draft, v) => setFilter(v)(draft)}
              onChange={(v) => edit(setFilter(v))}
            />
          </>
        )}
      </Prop>
      <TopControl
        label="Keep rows"
        value={item.top}
        first={number ? fieldRef(number.name) : "1"}
        dataset={item.dataset}
        change={(to) => change((t) => (t.top = to(t.top)))}
      />
      <Prop label="If empty, show">
        {(id) => (
          <DraftInput
            id={id}
            value={item.no_rows_text ?? ""}
            placeholder="Nothing"
            onCommit={(v) => edit(change((t) => (t.no_rows_text = v || null)))}
          />
        )}
      </Prop>
      <p className="muted">Select a cell to change its content, rows, columns and groups.</p>
    </>
  );
}

const CONTENTS = [
  ["", "Nothing"],
  ["text", "Text"],
  ["image", "Image"],
  ["barcode", "Barcode"],
  ["rectangle", "Free layout"],
  ["subreport", "Subreport"],
] as const;

function CellProperties({ at }: { at: CellRef }) {
  const report = useDesigner((s) => s.report);
  const table = findTable(report, at.table);
  const cell = getCell(report, at);
  if (!table || !cell) return null;
  const kind = cell.content;
  const structure = (fn: (t: Tablix) => void) =>
    edit((draft) => {
      const item = findItem(draft, at.table)?.item;
      if (item?.type !== "tablix") return;
      fn(item);
      fitTables(draft, item);
    });
  const row = at.part === "body" ? at.row : at.part === "rows" ? placedAt(table, "rows", at.path) : null;
  const column = at.part === "body" ? at.column : at.part === "columns" ? placedAt(table, "columns", at.path) : null;
  const title =
    at.part === "body" ? `Row ${at.row + 1}, column ${at.column + 1}` : at.part === "corner" ? "Corner" : "Heading";
  const height = row !== null ? table.rows[row]?.height : undefined;
  const width = column !== null ? table.columns[column] : undefined;
  return (
    <div className="properties">
      <h2>{title}</h2>
      <div>
        <Button kind="quiet" onClick={() => select({ items: [at.table] })} icon={<ArrowUp size={14} aria-hidden />}>
          {`Select ${at.table}`}
        </Button>
      </div>
      <Prop label="Content">
        {(id) => (
          <Select
            id={id}
            value={(kind?.type ?? "") as (typeof CONTENTS)[number][0]}
            options={CONTENTS}
            onChange={(type) =>
              edit((draft) => {
                const target = getCell(draft, at);
                if (target) target.content = type ? newKind(type as SimpleType) : null;
              })
            }
          />
        )}
      </Prop>
      {kind && (
        <KindProperties
          kind={kind}
          dataset={datasetAt(report, { table: at.table })}
          change={(draft, fn) => {
            const content = getCell(draft, at)?.content;
            if (content) fn(content);
          }}
        />
      )}
      {at.part === "body" && (
        <Prop label="Spans columns">
          {(id) => (
            <DraftInput
              id={id}
              inputMode="numeric"
              value={String(cell.col_span)}
              onCommit={(v) => structure((t) => setSpan(t, at.row, at.column, Math.trunc(Number(v)) || 1))}
            />
          )}
        </Prop>
      )}
      {row !== null && height !== undefined && (
        <Lines
          axis="rows"
          index={row}
          table={table}
          name={at.table}
          size={height}
          resize={(um) => structure((t) => t.rows[row] && (t.rows[row].height = um))}
          insert={(after) => structure((t) => insertRow(t, row, after))}
          remove={() => structure((t) => deleteRow(t, row))}
        />
      )}
      {column !== null && width !== undefined && (
        <Lines
          axis="columns"
          index={column}
          table={table}
          name={at.table}
          size={width}
          resize={(um) => structure((t) => (t.columns[column] = um))}
          insert={(after) => structure((t) => insertColumn(t, column, after))}
          remove={() => structure((t) => deleteColumn(t, column))}
        />
      )}
    </div>
  );
}

/** The first row or column under a heading. */
function placedAt(table: Tablix, axis: Axis, path: number[]) {
  const count = axis === "rows" ? table.rows.length : table.columns.length;
  for (let i = 0; i < count; i++) {
    const leaf = leafAt(table, axis, i);
    if (leaf && path.every((p, k) => leaf.path[k] === p)) return i;
  }
  return null;
}

interface LinesProps {
  axis: Axis;
  index: number;
  table: Tablix;
  name: string;
  size: number;
  resize: (um: number) => void;
  insert: (after: boolean) => void;
  remove: () => void;
}

/** The row or column a cell is in, and the groups around it. */
function Lines({ axis, index, table, name, size, resize, insert, remove }: LinesProps) {
  const rows = axis === "rows";
  const what = rows ? "row" : "column";
  const count = rows ? table.rows.length : table.columns.length;
  const leaf = leafAt(table, axis, index);
  const path = leaf?.path ?? [index];
  // From the innermost group outwards.
  const around = path.map((_, i) => path.slice(0, path.length - i));
  const member = leaf?.member;
  const setMember = (at: number[], fn: (m: Member) => void) =>
    edit((draft) => {
      const target = findTable(draft, name);
      const found = target && memberAt(groupsOf(target, axis), at);
      if (found) fn(found);
    });
  return (
    <>
      <h3>{rows ? `Row ${index + 1}` : `Column ${index + 1}`}</h3>
      <Length label={rows ? "Height" : "Width"} value={size} min={mm(1)} onChange={resize} />
      <div className="row wrap">
        <Button onClick={() => insert(false)} icon={<Plus size={14} aria-hidden />}>
          {rows ? "Above" : "Left"}
        </Button>
        <Button onClick={() => insert(true)} icon={<Plus size={14} aria-hidden />}>
          {rows ? "Below" : "Right"}
        </Button>
        <Button
          onClick={remove}
          disabled={count === 1}
          icon={<Trash2 size={14} aria-hidden />}
        >{`Delete ${what}`}</Button>
      </div>
      {rows && member && !member.group && (
        <Checkbox
          label="Repeat on every page"
          checked={member.repeat}
          onChange={(on) => setMember(path, (m) => (m.repeat = on))}
        />
      )}
      {member && (
        <Flag
          label={`Show ${what}`}
          value={member.visible ?? true}
          dataset={table.dataset}
          apply={(draft, v) => {
            const target = findTable(draft, name);
            const found = target && memberAt(groupsOf(target, axis), path);
            if (found) found.visible = v === true ? null : v;
          }}
          onChange={(v) => setMember(path, (m) => (m.visible = v === true ? null : v))}
        />
      )}
      {around.map((at) => {
        const m = memberAt(groupsOf(table, axis), at);
        return m?.group ? (
          <GroupProperties
            key={at.join()}
            axis={axis}
            path={at}
            member={m}
            table={table}
            name={name}
            setMember={setMember}
          />
        ) : null;
      })}
      <Button
        onClick={() => openDialog({ open: "group", table: name, axis, path: groupTarget(table, axis, path) })}
        icon={<Plus size={14} aria-hidden />}
      >
        {rows ? "Group rows by…" : "Group columns by…"}
      </Button>
    </>
  );
}

/** A new group goes around the outermost existing one, or around the row itself. */
function groupTarget(table: Tablix, axis: Axis, path: number[]) {
  for (let i = 1; i <= path.length; i++) {
    if (memberAt(groupsOf(table, axis), path.slice(0, i))?.group) return path.slice(0, i);
  }
  return path;
}

interface GroupProps {
  axis: Axis;
  path: number[];
  member: Member;
  table: Tablix;
  name: string;
  setMember: (at: number[], fn: (m: Member) => void) => void;
}

/** The last number among the fields of a dataset, as far as they are known. */
const useNumber = (dataset: string) =>
  useDesigner((s) => s.fields[dataset]?.findLast((f) => isNumber(f.type)));

function GroupProperties({ axis, path, member, table, name, setMember }: GroupProps) {
  const report = useDesigner((s) => s.report);
  const number = useNumber(table.dataset);
  const group = member.group;
  if (!group) return null;
  const inDraft = (draft: Report, fn: (m: NonNullable<Member["group"]>) => void) => {
    const target = findTable(draft, name);
    const found = target && memberAt(groupsOf(target, axis), path)?.group;
    if (found) fn(found);
  };
  const each = group.by.length === 0;
  const setFilter = (v: string) => (draft: Report) => inDraft(draft, (g) => (g.filter = v || null));
  /** An emptied expression is removed from its list. */
  const setBy = (i: number, v: string) => (draft: Report) =>
    inDraft(draft, (g) => {
      if (v) g.by[i] = v;
      else g.by.splice(i, 1);
    });
  const setSort = (i: number, v: string) => (draft: Report) =>
    inDraft(draft, (g) => {
      if (v) g.sort[i] = { by: v, descending: g.sort[i]?.descending ?? false };
      else g.sort.splice(i, 1);
    });
  const add = (label: string, set: (v: string) => (draft: Report) => void) =>
    openDialog({
      open: "expression",
      title: label,
      value: "",
      bare: true,
      dataset: table.dataset,
      apply: (draft, v) => set(v)(draft),
      onDone: (v) => v && edit(set(v)),
    });
  return (
    <fieldset className="group-box">
      <legend>{each ? "Every record" : `Group: ${group.name}`}</legend>
      <Prop label="Name">
        {(id) => (
          <DraftInput
            id={id}
            value={group.name}
            onCommit={(text) => {
              const to = text.trim();
              if (!to) return;
              if (groupNames(report).includes(to) || report.datasets.some((d) => d.name === to)) {
                notify(`"${to}" is already the name of a group or dataset.`, true);
              } else edit((draft) => inDraft(draft, (g) => (g.name = to)));
            }}
          />
        )}
      </Prop>
      {group.by.map((by, i) => (
        <ExpressionText
          key={`by${i}`}
          label={i === 0 ? "Group by" : "And by"}
          bare
          value={by}
          dataset={table.dataset}
          apply={(draft, v) => setBy(i, v)(draft)}
          onChange={(v) => edit(setBy(i, v.trim()))}
        />
      ))}
      {group.sort.map((sort, i) => (
        <Prop key={`sort${i}`} label={i === 0 ? "Sort by" : "Then by"}>
          {(id) => (
            <>
              <DraftInput id={id} value={sort.by} spellCheck={false} onCommit={(v) => edit(setSort(i, v.trim()))} />
              <IconButton
                label={sort.descending ? "Largest first" : "Smallest first"}
                onClick={() =>
                  edit((draft) => inDraft(draft, (g) => g.sort[i] && (g.sort[i].descending = !sort.descending)))
                }
              >
                {sort.descending ? <ArrowDown size={14} aria-hidden /> : <ArrowUp size={14} aria-hidden />}
              </IconButton>
            </>
          )}
        </Prop>
      ))}
      <ExpressionText
        label="Only where"
        bare
        value={group.filter ?? ""}
        placeholder="All"
        dataset={table.dataset}
        apply={(draft, v) => setFilter(v)(draft)}
        onChange={(v) => edit(setFilter(v.trim().replace(/^=/, "")))}
      />
      <TopControl
        label="Keep"
        value={group.top}
        first={number ? (each ? fieldRef(number.name) : `sum(${fieldRef(number.name)})`) : each ? "1" : "count()"}
        dataset={table.dataset}
        change={(to) => (draft) => inDraft(draft, (g) => (g.top = to(g.top)))}
      />
      {(group.filter || group.top) && (
        <p className="muted">
          Totals outside {each ? "these rows" : "this group"} still count what is left out here.
        </p>
      )}
      <div className="row wrap">
        {!each && <Button onClick={() => add("Group by", (v) => setBy(group.by.length, v))}>Add field</Button>}
        <Button onClick={() => add("Sort by", (v) => setSort(group.sort.length, v))}>Add sorting</Button>
      </div>
      {axis === "rows" && !each && (
        <>
          <Prop label="Page break">
            {(id) => (
              <Select
                id={id}
                value={member.page_break}
                options={[
                  ["none", "None"],
                  ["between", "Between groups"],
                  ["before", "Before each group"],
                  ["after", "After each group"],
                ]}
                onChange={(v) => setMember(path, (m) => (m.page_break = v))}
              />
            )}
          </Prop>
          <Checkbox
            label="Keep together on a page"
            checked={member.keep_together}
            onChange={(on) => setMember(path, (m) => (m.keep_together = on))}
          />
        </>
      )}
      {!each && (
        <Button
          onClick={() =>
            edit((draft) => {
              const item = findItem(draft, name)?.item;
              if (item?.type !== "tablix") return;
              removeGroup(item, axis, path);
              fitTables(draft, item);
            })
          }
          icon={<Trash2 size={14} aria-hidden />}
        >
          Remove group
        </Button>
      )}
    </fieldset>
  );
}
