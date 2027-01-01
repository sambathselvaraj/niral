import { ImageIcon } from "lucide-react";
import type { CSSProperties, ReactNode } from "react";
import type { Border, Borders, Item, ItemKind, Style } from "../types";
import { type ContainerId, displayText, isNumber, looksNumeric, type TextKind } from "./model";
import { CHART_COLORS, type ChartKind } from "./chart";
import { useDesigner } from "./store";
import { SubreportView } from "./Subreport";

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

/** What a part of a text can have of its own. */
function partStyle(style: Pick<Style, "size" | "color" | "font" | "bold" | "italic">, scale: number): CSSProperties {
  const size = typeof style.size === "number" ? style.size : 9;
  return {
    color: fixed(style.color) ?? "#000",
    fontFamily: `${FONTS[style.font] ?? `"${style.font}"`}, "Noto Sans"`,
    fontSize: `${(size * PX_PER_POINT * scale) / PX_PER_UM}px`,
    fontWeight: style.bold === true ? 700 : 400,
    fontStyle: style.italic === true ? "italic" : "normal",
  };
}

function textStyle(style: Style, scale: number): CSSProperties {
  return {
    ...boxStyle(style.background, style.border, scale),
    ...partStyle(style, scale),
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
  if (kind.parts?.length) {
    return (
      <div className="d-text" style={style}>
        {kind.parts.map((part, i) => {
          const { text, expression } = displayText(part.text);
          return (
            <span
              key={i}
              className={expression ? "d-expression" : undefined}
              style={partStyle({ ...kind.style, ...part }, scale)}
            >
              {text}
            </span>
          );
        })}
      </div>
    );
  }
  return (
    <div className="d-text" style={style}>
      <span className={shown.expression ? "d-expression" : undefined}>{shown.text}</span>
    </div>
  );
}

const BARS = [
  [0.9, 0.55],
  [0.62, 0.75],
  [0.45, 0.3],
];

/** A stand-in with made-up numbers. Only the preview knows the data. */
function ChartView({ kind, scale }: { kind: ChartKind; scale: number }) {
  const color = (i: number) => kind.colors[i] ?? CHART_COLORS[i];
  const two = kind.values.length > 1 || kind.series !== null;
  const size = (kind.text_size * PX_PER_POINT * scale) / PX_PER_UM;
  const title = displayText(kind.title);
  const values = kind.values.map((v) => displayText(`=${v.value}`).text).join(", ");
  return (
    <div className="d-chart" style={{ fontSize: `${size}px` }}>
      {title.text && <strong>{title.text}</strong>}
      <svg viewBox="0 0 100 50" preserveAspectRatio={kind.form === "pie" ? "xMidYMid" : "none"} aria-hidden>
        {kind.form === "pie" ? (
          <>
            <circle cx="50" cy="25" r="24" fill={color(0)} />
            <path d="M50 25V1A24 24 0 0 0 26 25Z" fill={color(1)} stroke="#fff" />
            <path d="M50 25H26A24 24 0 0 0 50 49Z" fill={color(2)} stroke="#fff" />
          </>
        ) : (
          <>
            {[12, 24, 36].map((at) =>
              kind.form === "bar" ? (
                <path key={at} d={`M${at * 2.4} 0V50`} className="grid" />
              ) : (
                <path key={at} d={`M0 ${at}H100`} className="grid" />
              ),
            )}
            {kind.form === "line" ? (
              <>
                <path d="M4 38L28 24L52 30L76 14L96 8" stroke={color(0)} className="series" />
                {two && <path d="M4 44L28 38L52 40L76 32L96 28" stroke={color(1)} className="series" />}
              </>
            ) : (
              BARS.map((pair, group) =>
                pair.slice(0, two ? 2 : 1).map((value, i) => {
                  const at = group / 3;
                  const thick = two && !kind.stacked ? 0.12 : 0.2;
                  const from = at + (two && !kind.stacked ? 0.03 + i * 0.13 : 0.067);
                  const share = kind.stacked && two ? 0.5 : 1;
                  const start = kind.stacked && i ? (pair[0] ?? 0) * share : 0;
                  return kind.form === "bar" ? (
                    <rect
                      key={`${group}${i}`}
                      y={from * 50}
                      height={thick * 50}
                      x={start * 100}
                      width={value * share * 100}
                      fill={color(i)}
                    />
                  ) : (
                    <rect
                      key={`${group}${i}`}
                      x={from * 100}
                      width={thick * 100}
                      y={50 - (start + value * share) * 50}
                      height={value * share * 50}
                      fill={color(i)}
                    />
                  );
                }),
              )
            )}
            <path d={kind.form === "bar" ? "M0 0V50" : "M0 50H100"} className="axis" />
          </>
        )}
      </svg>
      <span>
        {values} for each {displayText(`=${kind.category}`).text}
      </span>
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
        <div className="d-rectangle" data-container={container} style={boxStyle(kind.background, kind.border, scale)}>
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
    case "subreport":
      return <SubreportView id={kind.report} />;
    case "chart":
      return <ChartView kind={kind} scale={scale} />;
    case "tablix":
      // Tables have a view of their own, except for one that a script puts straight into a cell.
      return <div className="d-placeholder">Table</div>;
  }
}
