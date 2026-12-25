import { useState } from "react";
import type { JsonValue, Prompt } from "../types";
import { Button, Checkbox, Field } from "../ui";

export type Values = Record<string, JsonValue>;

const plain = (value: JsonValue | undefined) =>
  value === null || value === undefined ? "" : String(value);

const INPUT_TYPES = {
  text: "text",
  integer: "number",
  decimal: "number",
  date: "date",
  date_time: "datetime-local",
  boolean: "text",
} as const;

interface InputProps {
  prompt: Prompt;
  value: JsonValue;
  onChange: (value: JsonValue) => void;
}

/** The right input for one parameter. */
export function ParamInput({ prompt: p, value, onChange }: InputProps) {
  const label = p.label || p.name;
  if (p.options && p.multi) {
    const chosen = Array.isArray(value) ? value : [];
    return (
      <fieldset>
        <legend>{label}</legend>
        <div className="choices">
          {p.options.map((o) => (
            <Checkbox
              key={plain(o.value)}
              label={o.label}
              checked={chosen.includes(o.value)}
              onChange={(on) =>
                onChange(on ? [...chosen, o.value] : chosen.filter((v) => v !== o.value))
              }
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
      <Field label={label}>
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

export function startValues(prompts: Prompt[], earlier: Values = {}): Values {
  return Object.fromEntries(prompts.map((p) => [p.name, earlier[p.name] ?? p.default]));
}

/** Blank lines in a list are not values. */
export function cleaned(values: Values): Values {
  return Object.fromEntries(
    Object.entries(values).map(([name, v]) => [name, Array.isArray(v) ? v.filter((x) => x !== "") : v]),
  );
}

interface Props {
  prompts: Prompt[];
  initial?: Values | undefined;
  busy: boolean;
  onRun: (values: Values) => void;
}

export function ParamForm({ prompts, initial, busy, onRun }: Props) {
  const [values, setValues] = useState(() => startValues(prompts, initial));
  return (
    <form
      className="stack"
      onSubmit={(e) => {
        e.preventDefault();
        onRun(cleaned(values));
      }}
    >
      {prompts.map((p) => (
        <ParamInput
          key={p.name}
          prompt={p}
          value={values[p.name] ?? null}
          onChange={(value) => setValues({ ...values, [p.name]: value })}
        />
      ))}
      <Button type="submit" kind="primary" disabled={busy}>
        {busy ? "Running…" : "Run report"}
      </Button>
    </form>
  );
}
