import { ImageIcon } from "lucide-react";
import type { CSSProperties, ReactNode } from "react";
import type { Border, Borders, Item, ItemKind, Style } from "../types";
import { type ContainerId, displayText, isNumber, looksNumeric, type TextKind } from "./model";
import { useDesigner } from "./store";

export const PX_PER_UM = 96 / 25_400;
const PX_PER_POINT = 96 / 72;

const FONTS: Record<string, string> = {
  sans: '"Noto Sans"',
  serif: '"Noto Serif"',
  mono: '"Noto Sans Mono"',
};

/** Colors written as expressions cannot be shown before the report runs. */
const fixed = (color: string | null) => (color && !color.startsWith("=") ? color : undefined);

function borderStyle(border: Border | null, scale: number) {
  if (!border) return undefined;
  return `${Math.max(1, border.width * scale)}px solid ${fixed(border.color) ?? "#000"}`;
}

export function boxStyle(background: string | null, borders: Borders, scale: number): CSSProperties {
  return {
    background: fixed(background),
    borderTop: borderStyle(borders.top, scale),
    borderRight: borderStyle(borders.right, scale),
    borderBottom: borderStyle(borders.bottom, scale),
    borderLeft: borderStyle(borders.left, scale),
  };
}

const VERTICAL = { top: "start", middle: "center", bottom: "end" } as const;

function textStyle(style: Style, scale: number): CSSProperties {
  const size = typeof style.size === "number" ? style.size : 9;
  return {
    ...boxStyle(style.background, style.border, scale),
    color: fixed(style.color) ?? "#000",
    fontFamily: `${FONTS[style.font] ?? `"${style.font}"`}, "Noto Sans"`,
    fontSize: `${(size * PX_PER_POINT * scale) / PX_PER_UM}px`,
    fontWeight: style.bold === true ? 700 : 400,
    fontStyle: style.italic === true ? "italic" : "normal",
    textAlign: style.align === "auto" ? "start" : style.align,
    padding: `${style.padding * scale}px`,
    alignContent: VERTICAL[style.valign],
  };
}

function TextView({ kind, scale }: { kind: TextKind; scale: number }) {
  const fields = useDesigner((s) => s.fields);
  const shown = displayText(kind.text);
  const style = textStyle(kind.style, scale);
  if (kind.style.align === "auto") {
    const all = Object.values(fields).flat();
    const numbers = new Set(all.filter((f) => isNumber(f.type)).map((f) => f.name));
    if (looksNumeric(kind.text, kind.format, numbers)) style.textAlign = "end";
  }
  return (
    <div className="d-text" style={style}>
      <span className={shown.expression ? "d-expression" : undefined}>{shown.text}</span>
    </div>
  );
}

interface Props {
  kind: ItemKind;
  /** Screen pixels per micrometre. */
  scale: number;
  container: ContainerId;
  renderItem: (item: Item) => ReactNode;
}

/** Approximates how a component will look. The preview shows the real thing. */
export function KindView({ kind, scale, container, renderItem }: Props) {
  switch (kind.type) {
    case "text":
      return <TextView kind={kind} scale={scale} />;
    case "line":
      return (
        <svg className="d-line" aria-hidden>
          <line
            x1="0"
            y1="0"
            x2="100%"
            y2="100%"
            stroke={fixed(kind.color) ?? "#000"}
            strokeWidth={Math.max(1, kind.thickness * scale)}
          />
        </svg>
      );
    case "rectangle":
      return (
        <div
          className="d-rectangle"
          data-container={container}
          style={boxStyle(kind.background, kind.border, scale)}
        >
          {kind.items.map(renderItem)}
        </div>
      );
    case "image": {
      const uploaded = /^[0-9a-f-]{36}$/.test(kind.source);
      if (uploaded || kind.source.startsWith("data:")) {
        return (
          <img
            className="d-image"
            src={uploaded ? `/api/files/${kind.source}` : kind.source}
            alt=""
            draggable={false}
            style={{ objectFit: kind.fit === "stretch" ? "fill" : "contain" }}
          />
        );
      }
      return (
        <div className="d-placeholder">
          <ImageIcon size={16} aria-hidden />
          <span>{kind.source ? displayText(kind.source).text : "Choose an image"}</span>
        </div>
      );
    }
    case "barcode":
      return (
        <div className="d-placeholder">
          <span className={kind.symbology === "qr" ? "d-qr" : "d-bars"} aria-hidden />
          <span>{displayText(kind.value).text}</span>
        </div>
      );
    case "tablix":
      // Tables have a view of their own.
      return null;
  }
}
