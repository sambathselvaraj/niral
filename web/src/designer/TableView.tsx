import type { PointerEvent as ReactPointerEvent, ReactNode } from "react";
import type { Cell, Item } from "../types";
import { followPointer } from "./drag";
import { KindView } from "./ItemView";
import {
  type CellRef,
  cellContainer,
  coveredColumns,
  leafAt,
  mm,
  placeMembers,
  type TableKind,
} from "./model";
import { dragKey, editItem, select, useDesigner } from "./store";

interface Props {
  item: Item & TableKind;
  scale: number;
  selected: boolean;
  renderItem: (item: Item) => ReactNode;
  onMovePress: (e: ReactPointerEvent) => void;
}

const same = (a: CellRef | null, b: CellRef) => JSON.stringify(a) === JSON.stringify(b);

export function TableView({ item, scale, selected, renderItem, onMovePress }: Props) {
  const cell = useDesigner((s) => (s.selection.cell?.table === item.name ? s.selection.cell : null));
  const active = selected || cell !== null;
  const headerColumns = item.row_header_widths.length;
  const headerRows = item.column_header_heights.length;
  const px = (um: number) => `${um * scale}px`;
  const template = (sizes: number[]) => sizes.map(px).join(" ");

  const cellView = (ref: CellRef, content: Cell, area: string, key: string, label: string) => (
    <div
      key={key}
      role="button"
      tabIndex={active ? 0 : -1}
      aria-label={label}
      aria-pressed={same(cell, ref)}
      className={`d-cell ${same(cell, ref) ? "selected" : ""}`}
      style={{ gridArea: area }}
      data-cell={JSON.stringify(ref)}
      onPointerDown={(e) => {
        // The first press selects the table, the next one a cell in it.
        if (!active || e.button !== 0) return;
        e.stopPropagation();
        select({ cell: ref });
      }}
      onKeyDown={(e) => {
        if (e.key === "Enter" && e.target === e.currentTarget) select({ cell: ref });
      }}
    >
      {content.content && (
        <KindView
          kind={content.content}
          scale={scale}
          container={cellContainer(ref)}
          renderItem={renderItem}
        />
      )}
    </div>
  );

  const headers = (["rows", "columns"] as const).flatMap((part) =>
    placeMembers(item, part).flatMap((p) => {
      if (!p.member.header) return [];
      const [levels, leaves] =
        part === "rows"
          ? [`${p.level + 1} / ${p.levelEnd + 1}`, `${p.from + 1 + headerRows} / ${p.to + 1 + headerRows}`]
          : [`${p.level + 1} / ${p.levelEnd + 1}`, `${p.from + 1 + headerColumns} / ${p.to + 1 + headerColumns}`];
      const split = (range: string) => range.split(" / ");
      const [l1, l2] = split(levels);
      const [a, b] = split(leaves);
      const area = part === "rows" ? `${a} / ${l1} / ${b} / ${l2}` : `${l1} / ${a} / ${l2} / ${b}`;
      const ref: CellRef = { table: item.name, part, path: p.path };
      const what = p.member.group ? `group ${p.member.group.name}` : `${part.slice(0, -1)} ${p.from + 1}`;
      return [cellView(ref, p.member.header, area, `${part}${p.path.join()}`, `Heading of ${what}`)];
    }),
  );

  return (
    <div className="d-table-wrap">
      <div
        className="d-table"
        style={{
          gridTemplateColumns: template([...item.row_header_widths, ...item.columns]),
          gridTemplateRows: template([...item.column_header_heights, ...item.rows.map((r) => r.height)]),
        }}
      >
        {headerColumns > 0 &&
          headerRows > 0 &&
          cellView(
            { table: item.name, part: "corner" },
            item.corner,
            `1 / 1 / ${headerRows + 1} / ${headerColumns + 1}`,
            "corner",
            "Corner",
          )}
        {headers}
        {item.rows.flatMap((row, r) => {
          const covered = coveredColumns(row.cells);
          return row.cells.flatMap((content, c) => {
            if (covered.has(c)) return [];
            const [top, left] = [r + 1 + headerRows, c + 1 + headerColumns];
            const area = `${top} / ${left} / ${top + 1} / ${left + content.col_span}`;
            const ref: CellRef = { table: item.name, part: "body", row: r, column: c };
            return [cellView(ref, content, area, `${r},${c}`, `Row ${r + 1}, column ${c + 1}`)];
          });
        })}
      </div>
      {active && <TableFrame item={item} scale={scale} onMovePress={onMovePress} />}
    </div>
  );
}

/** The marks around a table being edited: a handle to move it, dividers, and its groups. */
function TableFrame({
  item,
  scale,
  onMovePress,
}: {
  item: Item & TableKind;
  scale: number;
  onMovePress: (e: ReactPointerEvent) => void;
}) {
  const heights = [...item.column_header_heights, ...item.rows.map((r) => r.height)];
  const widths = [...item.row_header_widths, ...item.columns];
  const edge = (sizes: number[], i: number) =>
    sizes.slice(0, i + 1).reduce((a, b) => a + b, 0) * scale;
  const rowTop = (r: number) => edge(heights, item.column_header_heights.length + r - 1);

  const dragDivider = (e: ReactPointerEvent, axis: "x" | "y", index: number) => {
    if (e.button !== 0) return;
    e.stopPropagation();
    const sizes = axis === "x" ? widths : heights;
    const before = sizes[index] ?? 0;
    const start = axis === "x" ? e.clientX : e.clientY;
    const key = dragKey();
    const apply = (client: number) => {
      const wanted = before + (client - start) / scale;
      const step = useDesigner.getState().snap ? 500 : 10;
      const size = Math.max(mm(axis === "x" ? 2 : 1), Math.round(wanted / step) * step);
      editItem(
        item.name,
        (draft) => {
          if (draft.type !== "tablix") return;
          if (axis === "x") {
            const headers = draft.row_header_widths.length;
            if (index < headers) draft.row_header_widths[index] = size;
            else draft.columns[index - headers] = size;
          } else {
            const headers = draft.column_header_heights.length;
            const row = draft.rows[index - headers];
            if (index < headers) draft.column_header_heights[index] = size;
            else if (row) row.height = size;
          }
        },
        key,
      );
    };
    followPointer(e, {
      move: (p) => apply(axis === "x" ? p.clientX : p.clientY),
      end: (p) => apply(axis === "x" ? p.clientX : p.clientY),
      cancel: () => apply(start),
    });
  };

  // One bracket per group, further out the higher up it is.
  const groups = placeMembers(item, "rows").filter((p) => p.member.group);
  const depth = Math.max(0, ...groups.map((g) => g.path.length));
  return (
    <>
      <button
        type="button"
        className="d-move"
        aria-label={`Move ${item.name}. Use the arrow keys.`}
        title="Drag to move the table"
        onPointerDown={(e) => {
          e.stopPropagation();
          select({ items: [item.name] });
          onMovePress(e);
        }}
        onFocus={() => {
          if (!useDesigner.getState().selection.items.includes(item.name)) select({ items: [item.name] });
        }}
      >
        ✥
      </button>
      <div className="d-gutter" aria-hidden>
        {item.rows.map((row, r) => {
          const member = leafAt(item, "rows", r)?.member;
          const mark = member?.group ? "≡" : member?.repeat ? "⤓" : "";
          return (
            <div
              key={r}
              className="d-row-mark"
              title={member?.group ? "Once per record or group" : member?.repeat ? "Repeats on every page" : "Once"}
              style={{ top: rowTop(r), height: row.height * scale }}
            >
              {mark}
            </div>
          );
        })}
        {groups.map((g) => (
          <div
            key={g.path.join()}
            className="d-bracket"
            title={g.member.group?.name}
            style={{
              top: rowTop(g.from) + 1,
              height: rowTop(g.to) - rowTop(g.from) - 2,
              right: 18 + (depth - g.path.length) * 6,
            }}
          />
        ))}
      </div>
      {widths.map((_, i) => (
        <div
          key={`x${i}`}
          className="d-divider x"
          style={{ left: edge(widths, i) }}
          onPointerDown={(e) => dragDivider(e, "x", i)}
        />
      ))}
      {heights.map((_, i) => (
        <div
          key={`y${i}`}
          className="d-divider y"
          style={{ top: edge(heights, i) }}
          onPointerDown={(e) => dragDivider(e, "y", i)}
        />
      ))}
    </>
  );
}
