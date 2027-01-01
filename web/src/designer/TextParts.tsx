import { ArrowDown, ArrowUp, Plus, Trash2 } from "lucide-react";
import { useId } from "react";
import type { ItemKind, Report, TextPart } from "../types";
import { Button, IconButton } from "../ui";
import { Color, ExpressionText, Flag, FormatControl } from "./controls";
import { joinParts, type TextKind } from "./model";
import { edit } from "./store";

interface Props {
  kind: TextKind & { parts: TextPart[] };
  dataset: string | undefined;
  change: (draft: Report, fn: (kind: ItemKind) => void) => void;
}

/** The parts of a text, each with its own look. */
export function TextParts({ kind, dataset, change }: Props) {
  const all = (draft: Report, fn: (parts: TextPart[]) => void) =>
    change(draft, (k) => k.type === "text" && k.parts && fn(k.parts));
  const move = (from: number, to: number) =>
    edit((draft) =>
      all(draft, (parts) => {
        const [part] = parts.splice(from, 1);
        if (part) parts.splice(to, 0, part);
      }),
    );
  return (
    <>
      {kind.parts.map((part, i) => (
        <Part
          // Parts have no name, and moving one keeps nothing but what is in it.
          key={i}
          index={i}
          count={kind.parts.length}
          part={part}
          kind={kind}
          dataset={dataset}
          apply={(draft, fn) => all(draft, (parts) => parts[i] && fn(parts[i]))}
          onMove={(to) => move(i, to)}
          onRemove={() => edit((draft) => all(draft, (parts) => parts.splice(i, 1)))}
        />
      ))}
      <div className="row wrap">
        <Button
          icon={<Plus size={14} aria-hidden />}
          onClick={() => edit((draft) => all(draft, (parts) => parts.push({ text: "Text" })))}
        >
          Add part
        </Button>
        <Button onClick={() => edit((draft) => change(draft, (k) => k.type === "text" && joinParts(k)))}>
          Use one look
        </Button>
      </div>
      <p className="muted">What a part does not set comes from the text style below.</p>
    </>
  );
}

interface PartProps {
  index: number;
  count: number;
  part: TextPart;
  kind: TextKind;
  dataset: string | undefined;
  apply: (draft: Report, fn: (part: TextPart) => void) => void;
  onMove: (to: number) => void;
  onRemove: () => void;
}

function Part({ index, count, part, kind, dataset, apply, onMove, onRemove }: PartProps) {
  const newLine = useId();
  const name = `part ${index + 1}`;
  const set = (fn: (part: TextPart) => void) => edit((draft) => apply(draft, fn));
  const startsLine = part.text.startsWith("\n");
  const fixed = !part.text.startsWith("=");
  const text = startsLine ? part.text.slice(1) : part.text;
  const setText = (p: TextPart, v: string) => {
    p.text = (p.text.startsWith("\n") && !v.startsWith("=") ? "\n" : "") + v;
  };
  const setSize = (p: TextPart, v: string) => {
    const size = Number(v.replace(",", "."));
    if (v.startsWith("=")) p.size = v;
    else if (size) p.size = Math.min(500, Math.max(1, size));
    else delete p.size;
  };
  const setColor = (p: TextPart, v: string) => {
    if (v) p.color = v;
    else delete p.color;
  };
  const flag = (label: string, key: "bold" | "italic") => (
    <Flag
      label={label}
      value={part[key] ?? kind.style[key]}
      dataset={dataset}
      apply={(draft, v) => apply(draft, (p) => (p[key] = v))}
      onChange={(v) => set((p) => (p[key] = v))}
    />
  );
  return (
    <fieldset className="group-box">
      <legend>{`Part ${index + 1}`}</legend>
      <ExpressionText
        label="Text"
        value={text}
        dataset={dataset}
        apply={(draft, v) => apply(draft, (p) => setText(p, v))}
        onChange={(v) => set((p) => setText(p, v))}
      />
      {fixed && (
        <div className="prop">
          <label htmlFor={newLine}>On a new line</label>
          <div className="prop-value">
            <input
              id={newLine}
              type="checkbox"
              checked={startsLine}
              onChange={(e) => {
                const on = e.target.checked;
                set((p) => (p.text = on ? `\n${p.text}` : p.text.replace(/^\n/, "")));
              }}
            />
          </div>
        </div>
      )}
      {!fixed && (
        <FormatControl
          value={part.format ?? null}
          onChange={(format) =>
            set((p) => {
              if (format) p.format = format;
              else delete p.format;
            })
          }
        />
      )}
      {flag("Bold", "bold")}
      {flag("Italic", "italic")}
      <ExpressionText
        label="Size (pt)"
        value={part.size === undefined ? "" : String(part.size)}
        placeholder={String(kind.style.size)}
        dataset={dataset}
        apply={(draft, v) => apply(draft, (p) => setSize(p, v))}
        onChange={(v) => set((p) => setSize(p, v.trim()))}
      />
      <Color
        label="Color"
        optional
        value={part.color ?? null}
        dataset={dataset}
        apply={(draft, v) => apply(draft, (p) => setColor(p, v))}
        onChange={(v) => set((p) => setColor(p, v))}
      />
      <div className="row">
        <IconButton label={`Move ${name} up`} disabled={index === 0} onClick={() => onMove(index - 1)}>
          <ArrowUp size={14} aria-hidden />
        </IconButton>
        <IconButton label={`Move ${name} down`} disabled={index === count - 1} onClick={() => onMove(index + 1)}>
          <ArrowDown size={14} aria-hidden />
        </IconButton>
        <IconButton label={`Remove ${name}`} disabled={count === 1} onClick={onRemove}>
          <Trash2 size={14} aria-hidden />
        </IconButton>
      </div>
    </fieldset>
  );
}
