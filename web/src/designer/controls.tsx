// Inputs of the property panel. Each reports a finished value, so typing is one step to undo.
import { Sigma, X } from "lucide-react";
import { type ReactNode, useId } from "react";
import { notify } from "../ui/announce";
import type { Border, Borders, Report, Top } from "../types";
import { DraftInput, IconButton, Select } from "../ui";
import { openDialog } from "./dialogs";
import { mm } from "./model";
import { edit } from "./store";

export function Prop({ label, children }: { label: string; children: (id: string) => ReactNode }) {
  const id = useId();
  return (
    <div className="prop">
      <label htmlFor={id}>{label}</label>
      <div className="prop-value">{children(id)}</div>
    </div>
  );
}

const shown = (um: number) => String(Math.round(um / 10) / 100);

/** A length, shown in millimetres. */
export function Length({
  label,
  value,
  onChange,
  min = 0,
  disabled,
}: {
  label: string;
  value: number;
  onChange: (um: number) => void;
  min?: number;
  disabled?: boolean;
}) {
  return (
    <Prop label={label}>
      {(id) => (
        <>
          <DraftInput
            id={id}
            inputMode="decimal"
            value={shown(value)}
            disabled={disabled}
            onCommit={(text) => {
              const number = Number(
                text
                  .trim()
                  .replace(",", ".")
                  .replace(/\s*mm$/, ""),
              );
              if (!text.trim() || !Number.isFinite(number)) notify(`"${text}" is not a length.`, true);
              else onChange(Math.max(min, mm(number)));
            }}
          />
          <span className="unit">mm</span>
        </>
      )}
    </Prop>
  );
}

interface ExpressionProps {
  label: string;
  value: string;
  dataset: string | undefined;
  bare?: boolean;
  apply: (draft: Report, value: string) => void;
  onChange: (value: string) => void;
}

/** Opens the expression editor for a property. */
export function ExpressionButton({ label, onChange, ...request }: ExpressionProps) {
  const { bare, value } = request;
  // Yes and no are plain values, even though the editor shows them as expressions.
  const active = bare ? value !== "" : value.startsWith("=") && value !== "=true" && value !== "=false";
  return (
    <IconButton
      label={`Edit ${label.toLowerCase()} as an expression`}
      pressed={active}
      onClick={() => openDialog({ open: "expression", title: label, onDone: onChange, ...request })}
    >
      <Sigma size={14} aria-hidden />
    </IconButton>
  );
}

/** Text that may also be an expression. */
export function ExpressionText({ placeholder, ...props }: ExpressionProps & { placeholder?: string }) {
  return (
    <Prop label={props.label}>
      {(id) => (
        <>
          <DraftInput
            id={id}
            value={props.value}
            placeholder={placeholder}
            spellCheck={false}
            onCommit={props.onChange}
          />
          <ExpressionButton {...props} />
        </>
      )}
    </Prop>
  );
}

const FORMATS = [
  ["", "Automatic"],
  ["N0", "1,234"],
  ["N2", "1,234.56"],
  ["C2", "Currency"],
  ["P1", "Percent"],
  ["d", "Short date"],
  ["D", "Long date"],
  ["g", "Date and time"],
] as const;

/** How a number or date is written. */
export function FormatControl({ value, onChange }: { value: string | null; onChange: (format: string | null) => void }) {
  const known = FORMATS.some(([f]) => f === (value ?? ""));
  return (
    <Prop label="Format">
      {(id) => (
        <>
          <Select
            id={id}
            value={known ? (value ?? "") : "custom"}
            options={[...FORMATS, ["custom", "Custom"] as const] as [string, string][]}
            onChange={(f) => onChange(f === "custom" ? (value ?? "yyyy-MM-dd") : f || null)}
          />
          <DraftInput
            aria-label="Format code"
            title="For example N2, C0, P1, d or yyyy-MM-dd"
            className="short"
            value={value ?? ""}
            onCommit={(f) => onChange(f.trim() || null)}
          />
        </>
      )}
    </Prop>
  );
}

const KEEP = [
  ["all", "All"],
  ["largest", "The largest"],
  ["smallest", "The smallest"],
] as const;

/** Keeps only the largest or smallest few. */
export function TopControl({
  label,
  value,
  first,
  dataset,
  change,
}: {
  label: string;
  value: Top | null;
  /** What to compare by until something else is chosen. */
  first: string;
  dataset: string;
  change: (to: (top: Top | null) => Top | null) => (draft: Report) => void;
}) {
  const changed = (changes: Partial<Top>) => change((top) => top && { ...top, ...changes });
  const set = (changes: Partial<Top>) => edit(changed(changes));
  const setCount = (text: string) => {
    const number = Number(text.trim().replace(",", "."));
    if (text.trim().startsWith("=")) set({ count: text.trim() });
    else if (text.trim() && number >= 0) set({ count: number });
  };
  return (
    <>
      <Prop label={label}>
        {(id) => (
          <Select
            id={id}
            value={!value ? "all" : value.smallest ? "smallest" : "largest"}
            options={KEEP}
            onChange={(keep) =>
              edit(
                change((top) =>
                  keep === "all"
                    ? null
                    : { ...(top ?? { by: first, count: 10, percent: false }), smallest: keep === "smallest" },
                ),
              )
            }
          />
        )}
      </Prop>
      {value && (
        <>
          <Prop label="How many">
            {(id) => (
              <>
                <DraftInput
                  id={id}
                  className="count"
                  title="A number, or an expression such as =params.count"
                  spellCheck={false}
                  value={String(value.count)}
                  onCommit={setCount}
                />
                <Select
                  aria-label="How many, as"
                  value={value.percent ? "percent" : "number"}
                  options={[
                    ["number", "Number"],
                    ["percent", "Percent"],
                  ]}
                  onChange={(unit) => set({ percent: unit === "percent" })}
                />
              </>
            )}
          </Prop>
          <ExpressionText
            label="Compared by"
            bare
            value={value.by}
            dataset={dataset}
            apply={(draft, by) => by && changed({ by })(draft)}
            onChange={(by) => by.trim() && set({ by: by.trim().replace(/^=/, "") })}
          />
        </>
      )}
    </>
  );
}

const isHex = (color: string) => /^#[0-9a-f]{6}$/i.test(color);

/** A color, an expression giving one, or nothing where that is allowed. */
export function Color({
  optional,
  plain,
  ...props
}: Omit<ExpressionProps, "value"> & {
  value: string | null;
  optional?: boolean;
  /** No expressions. */ plain?: boolean;
}) {
  const { label, value, onChange } = props;
  return (
    <Prop label={label}>
      {(id) => (
        <>
          <input
            type="color"
            aria-label={`${label}, pick`}
            className={value ? "" : "none"}
            value={value && isHex(value) ? value : "#ffffff"}
            onChange={(e) => onChange(e.target.value)}
          />
          <DraftInput
            id={id}
            value={value ?? ""}
            placeholder="None"
            spellCheck={false}
            onCommit={(text) => {
              const color = text.trim();
              const hex = /^[0-9a-f]{6}$/i.test(color) ? `#${color}` : color;
              if (isHex(hex) || (!plain && color.startsWith("=")) || (optional && color === "")) onChange(hex);
              else notify(`"${text}" is not a color. Use a value such as #3142c4.`, true);
            }}
          />
          {optional && value && (
            <IconButton label={`Remove ${label.toLowerCase()}`} onClick={() => onChange("")}>
              <X size={14} aria-hidden />
            </IconButton>
          )}
          {!plain && <ExpressionButton {...props} value={value ?? ""} />}
        </>
      )}
    </Prop>
  );
}

/** Yes or no, or an expression deciding it. */
export function Flag({
  value,
  onChange,
  ...props
}: Omit<ExpressionProps, "value" | "onChange" | "apply"> & {
  value: boolean | string;
  onChange: (value: boolean | string) => void;
  apply: (draft: Report, value: boolean | string) => void;
}) {
  const text = typeof value === "string" ? value : value ? "=true" : "=false";
  // An emptied expression leaves the usual state behind.
  const parse = (code: string) => (code === "=true" || code === "" ? true : code === "=false" ? false : code);
  return (
    <Prop label={props.label}>
      {(id) => (
        <>
          {typeof value === "string" ? (
            <DraftInput id={id} value={value} spellCheck={false} onCommit={(t) => onChange(parse(t))} />
          ) : (
            <input id={id} type="checkbox" checked={value} onChange={(e) => onChange(e.target.checked)} />
          )}
          <span className="push" />
          <ExpressionButton
            {...props}
            value={text}
            apply={(draft, code) => props.apply(draft, parse(code))}
            onChange={(code) => onChange(parse(code))}
          />
        </>
      )}
    </Prop>
  );
}

const SIDES = ["top", "right", "bottom", "left"] as const;

/** Which sides have a line. Thickness and color are shared by all of them. */
export function BorderControl({
  value,
  onChange,
}: {
  value: Borders;
  onChange: (change: (borders: Borders) => void) => void;
}) {
  const first = SIDES.map((s) => value[s]).find((b) => b !== null) ?? null;
  const line: Border = first ?? { width: 250, color: "#000000" };
  const setAll = (changes: Partial<Border>) =>
    onChange((b) => {
      for (const side of SIDES) if (b[side]) b[side] = { ...line, ...b[side], ...changes };
    });
  return (
    <>
      <div className="prop" role="group" aria-label="Border sides">
        <span>Border</span>
        <div className="prop-value">
          {SIDES.map((side) => (
            <button
              key={side}
              type="button"
              className={`side ${side}`}
              aria-label={`Border ${side}`}
              title={`Border ${side}`}
              aria-pressed={value[side] !== null}
              onClick={() => onChange((b) => (b[side] = b[side] ? null : { ...line }))}
            />
          ))}
        </div>
      </div>
      {first && (
        <>
          <Length label="Line width" value={first.width} min={10} onChange={(width) => setAll({ width })} />
          <Prop label="Line color">
            {(id) => (
              <input
                id={id}
                type="color"
                value={isHex(first.color) ? first.color : "#000000"}
                onChange={(e) => setAll({ color: e.target.value })}
              />
            )}
          </Prop>
        </>
      )}
    </>
  );
}
