import { useEffect, useRef, useState } from "react";
import type { JsonValue, Prompt } from "../types";
import { Button, canSubmit, Checkbox, ErrorNote, Field } from "../ui";

export type Values = Record<string, JsonValue>;

const plain = (value: JsonValue | undefined) => (value === null || value === undefined ? "" : String(value));

const INPUT_TYPES = {
  text: "text",
  integer: "number",
  decimal: "number",
  date: "date",
  date_time: "datetime-local",
  boolean: "text",
} as const;

interface InputProps {
  prompt: Omit<Prompt, "needs" | "hidden">;
  hint?: string | undefined;
  value: JsonValue;
  onChange: (value: JsonValue) => void;
}

/** The right input for one parameter. */
export function ParamInput({ prompt: p, hint, value, onChange }: InputProps) {
  const label = p.label || p.name;
  if (p.options && p.multi) {
    const chosen = Array.isArray(value) ? value : [];
    return (
      <fieldset>
        <legend>{label}</legend>
        {hint && <p className="hint">{hint}</p>}
        <div className="choices">
          {p.options.map((o) => (
            <Checkbox
              key={plain(o.value)}
              label={o.label}
              checked={chosen.includes(o.value)}
              onChange={(on) => onChange(on ? [...chosen, o.value] : chosen.filter((v) => v !== o.value))}
            />
          ))}
        </div>
      </fieldset>
    );
  }
  if (p.options || p.type === "boolean") {
    const options = p.options ?? [
      { value: true, label: "Yes" },
      { value: false, label: "No" },
    ];
    const at = options.findIndex((o) => plain(o.value) === plain(value));
    return (
      <Field label={label} hint={hint}>
        {(ids) => (
          <select
            {...ids}
            required={p.required}
            value={at < 0 ? "" : String(at)}
            onChange={(e) => onChange(options[Number(e.target.value || -1)]?.value ?? null)}
          >
            <option value="">{p.required ? "Choose…" : "Any"}</option>
            {options.map((o, i) => (
              <option key={i} value={i}>
                {o.label}
              </option>
            ))}
          </select>
        )}
      </Field>
    );
  }
  if (p.multi) {
    const lines = Array.isArray(value) ? value.map(plain).join("\n") : plain(value);
    return (
      <Field label={label} hint="One value per line">
        {(ids) => (
          <textarea
            {...ids}
            rows={3}
            required={p.required}
            value={lines}
            onChange={(e) => onChange(e.target.value.split("\n"))}
          />
        )}
      </Field>
    );
  }
  return (
    <Field label={label}>
      {(ids) => (
        <input
          {...ids}
          type={INPUT_TYPES[p.type]}
          step={p.type === "decimal" ? "any" : undefined}
          required={p.required}
          value={p.type === "date_time" ? plain(value).replace(" ", "T").slice(0, 16) : plain(value)}
          onChange={(e) => onChange(e.target.value)}
        />
      )}
    </Field>
  );
}

/** What is left of a value now that the choices may be others. Nothing means the value to start with. */
function fitting(p: Prompt, value: JsonValue | undefined): JsonValue | undefined {
  if (!p.options || p.needs.length === 0 || value === undefined || plain(value) === "") return value;
  const known = new Set(p.options.map((o) => plain(o.value)));
  if (!Array.isArray(value)) return known.has(plain(value)) ? value : undefined;
  const left = value.filter((v) => known.has(plain(v)));
  return left.length > 0 ? left : undefined;
}

/** The entered values that still count. */
export function stillFitting(prompts: Prompt[], entered: Values): Values {
  const kept = Object.entries(entered).flatMap(([name, value]) => {
    const p = prompts.find((p) => p.name === name);
    const left = p ? fitting(p, value) : value;
    return left === undefined ? [] : [[name, left] as const];
  });
  return Object.fromEntries(kept);
}

/** Says why there is nothing to choose from yet. */
export function waitsFor(p: Prompt, prompts: Prompt[]): string | undefined {
  if (p.needs.length === 0 || p.options?.length !== 0) return undefined;
  const names = p.needs.map((name) => prompts.find((o) => o.name === name)?.label || name);
  return `The choices depend on ${names.join(" and ")}.`;
}

export type LoadPrompts = (entered: Values) => Promise<Prompt[]>;

/** Long enough to type a few digits. */
const PAUSE = 300;

/** Asks for the questions again when something is entered that others depend on. */
export function useDependent(first: Prompt[], load: LoadPrompts) {
  const [later, setLater] = useState<{ first: Prompt[]; prompts: Prompt[] } | null>(null);
  const [error, setError] = useState<unknown>(null);
  const timer = useRef(0);
  const latest = useRef(0);
  useEffect(
    () => () => {
      clearTimeout(timer.current);
      latest.current = -1;
    },
    [],
  );
  const prompts = later?.first === first ? later.prompts : first;
  const entered = (name: string, values: Values) => {
    if (!prompts.some((p) => p.needs.includes(name))) return;
    clearTimeout(timer.current);
    const turn = ++latest.current;
    timer.current = window.setTimeout(() => {
      load(cleaned(values)).then(
        (prompts) => {
          // Answers can overtake each other.
          if (turn !== latest.current) return;
          setLater({ first, prompts });
          setError(null);
        },
        (e: unknown) => turn === latest.current && setError(e),
      );
    }, PAUSE);
  };
  return { prompts, error, entered };
}

/** Blank lines in a list are not values. */
export function cleaned(values: Values): Values {
  return Object.fromEntries(
    Object.entries(values).map(([name, v]) => [name, Array.isArray(v) ? v.filter((x) => x !== "") : v]),
  );
}

interface Props {
  prompts: Prompt[];
  load: LoadPrompts;
  initial?: Values | undefined;
  busy: boolean;
  onRun: (values: Values) => void;
}

export function ParamForm({ prompts: first, load, initial, busy, onRun }: Props) {
  const { prompts, error, entered } = useDependent(first, load);
  // Only what somebody entered. The rest follows the report, also when its choices change.
  const [own, setOwn] = useState<Values>(initial ?? {});
  const fits = stillFitting(prompts, own);
  const values: Values = Object.fromEntries(prompts.map((p) => [p.name, fits[p.name] ?? p.default]));
  return (
    <form
      className="stack"
      onSubmit={(e) => {
        e.preventDefault();
        if (canSubmit(e)) onRun(cleaned(values));
      }}
    >
      {prompts.map((p) => (
        <ParamInput
          key={p.name}
          prompt={p}
          hint={waitsFor(p, prompts)}
          value={values[p.name] ?? null}
          onChange={(value) => {
            setOwn({ ...own, [p.name]: value });
            entered(p.name, { ...values, [p.name]: value });
          }}
        />
      ))}
      <ErrorNote error={error} />
      <Button type="submit" kind="primary" disabled={busy}>
        {busy ? "Running…" : "Run report"}
      </Button>
    </form>
  );
}
