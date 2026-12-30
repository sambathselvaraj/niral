import { type PointerEvent as ReactPointerEvent, useCallback, useMemo, useRef, useState } from "react";
import { announce } from "../ui/announce";
import type { Item, Section } from "../types";
import { followPointer, targetAt, useDrag } from "./drag";
import {
  bodyRoom,
  type Box,
  type Guides,
  guidesFrom,
  type Handle,
  resize,
  type Snapped,
  snapMove,
} from "./geometry";
import { KindView, PX_PER_UM } from "./ItemView";
import {
  type ContainerId,
  containerItems,
  findItem,
  mm,
  placeItem,
  SECTIONS,
  type SectionName,
} from "./model";
import { dragKey, edit, editItem, select, toggleItem, useDesigner } from "./store";
import { TableView } from "./TableView";

const TITLES: Record<SectionName, string> = {
  page_header: "Page header",
  body: "Body",
  page_footer: "Page footer",
};

const HANDLES: Handle[] = ["nw", "n", "ne", "e", "se", "s", "sw", "w"];

/** What is being dragged right now. The report itself only changes on release. */
interface Active {
  /** Distance moved, for every selected item. */
  dx: number;
  dy: number;
  names: string[];
  /** Set while resizing. */
  box: Box | null;
  /** Set where something lines up. */
  lines: { container: ContainerId; at: Snapped["lines"] } | null;
}

export function Canvas() {
  const report = useDesigner((s) => s.report);
  const zoom = useDesigner((s) => s.zoom);
  const scale = PX_PER_UM * zoom;
  const { page } = report;
  const width = page.width - page.margin_left - page.margin_right;
  const room = bodyRoom(report);
  // The body grows with its content; the page header and footer never do.
  const content = Math.max(0, ...report.body.items.map((i) => i.y + i.height));
  const heights: Record<SectionName, number> = {
    page_header: report.page_header.height,
    body: Math.max(room, content),
    page_footer: report.page_footer.height,
  };
  const [active, setActive] = useState<Active | null>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const deselect = (e: ReactPointerEvent) => {
    if (e.target === e.currentTarget) select({});
  };

  return (
    <div className="canvas" ref={scroller} onPointerDown={deselect}>
      <div className="paper" style={{ width: page.width * scale }}>
        <Ruler start={page.margin_left} length={width} scale={scale} />
        <div
          className="sheet"
          style={{
            minHeight: page.height * scale,
            paddingTop: page.margin_top * scale,
            paddingRight: page.margin_right * scale,
            paddingBottom: page.margin_bottom * scale,
            paddingLeft: page.margin_left * scale,
          }}
          onPointerDown={deselect}
        >
          {SECTIONS.map((name) => (
            <SectionView
              key={name}
              name={name}
              section={report[name]}
              height={heights[name]}
              margin={page.margin_left}
              pageEnd={name === "body" && content > room ? room : null}
              scale={scale}
              active={active}
              setActive={setActive}
            />
          ))}
        </div>
      </div>
      <DragGhost />
    </div>
  );
}

/** Counts from the left margin, like the positions of components. */
function Ruler({ start, length, scale }: { start: number; length: number; scale: number }) {
  const marks = Array.from({ length: Math.floor(length / mm(10)) + 1 }, (_, i) => i);
  return (
    <svg className="ruler" aria-hidden width={length * scale} height={18} style={{ marginLeft: start * scale }}>
      {marks.map((i) => (
        <g key={i} transform={`translate(${i * mm(10) * scale} 0)`}>
          <line y1={12} y2={18} />
          <line x1={mm(5) * scale} x2={mm(5) * scale} y1={15} y2={18} />
          <text x={i === 0 ? 0 : 2} y={11}>
            {i}
          </text>
        </g>
      ))}
    </svg>
  );
}

interface SectionProps {
  name: SectionName;
  section: Section;
  /** As drawn. */
  height: number;
  /** Paper to the left of the section. */
  margin: number;
  /** Where the first page is full, if the section goes on after it. */
  pageEnd: number | null;
  scale: number;
  active: Active | null;
  setActive: (active: Active | null) => void;
}

function SectionView({ name, section, height, margin, pageEnd, scale, active, setActive }: SectionProps) {
  const selected = useDesigner((s) => s.selection.section === name);
  const count = section.items.length;

  const dragEdge = (e: ReactPointerEvent) => {
    if (e.button !== 0) return;
    e.stopPropagation();
    const before = section.height;
    const key = dragKey();
    // The footer stands on the bottom margin, so it grows upwards.
    const direction = name === "page_footer" ? -1 : 1;
    const apply = (clientY: number) => {
      const wanted = before + (direction * (clientY - e.clientY)) / scale;
      edit((draft) => {
        draft[name].height = Math.max(0, Math.round(wanted / 1000) * 1000);
      }, key);
    };
    followPointer(e, {
      move: (p) => apply(p.clientY),
      end: (p) => apply(p.clientY),
      cancel: () => apply(e.clientY),
    });
  };

  return (
    <section className={`band ${name} ${selected ? "selected" : ""}`} aria-label={TITLES[name]}>
      <button
        type="button"
        className="band-title"
        style={{ right: `calc(100% + ${margin * scale}px)` }}
        aria-pressed={selected}
        onClick={() => select({ section: name })}
      >
        {TITLES[name]}
      </button>
      <div
        className="band-area"
        data-container={name}
        style={{ height: height * scale, backgroundSize: `${mm(5) * scale}px ${mm(5) * scale}px` }}
        onPointerDown={(e) => {
          if (e.target === e.currentTarget) select({ section: name });
        }}
      >
        <Items items={section.items} container={name} scale={scale} active={active} setActive={setActive} />
        {count === 0 && <p className="band-empty">{name === "body" ? "Drag components or fields here" : ""}</p>}
        {active?.lines?.container === name && <Lines lines={active.lines.at} scale={scale} />}
        {pageEnd !== null && (
          <div className="page-end" style={{ top: pageEnd * scale }}>
            <span>End of the first page</span>
          </div>
        )}
        {name !== "body" && <div className="band-edge" onPointerDown={dragEdge} title="Drag to change the height" />}
      </div>
    </section>
  );
}

function Lines({ lines, scale }: { lines: Snapped["lines"]; scale: number }) {
  return (
    <>
      {lines.x !== null && <div className="snap-line x" style={{ left: lines.x * scale }} />}
      {lines.y !== null && <div className="snap-line y" style={{ top: lines.y * scale }} />}
    </>
  );
}

interface ItemsProps {
  items: Item[];
  container: ContainerId;
  scale: number;
  active: Active | null;
  setActive: (active: Active | null) => void;
}

function Items({ items, container, scale, active, setActive }: ItemsProps) {
  return items.map((item) => (
    <ItemFrame
      key={item.name}
      item={item}
      container={container}
      scale={scale}
      active={active}
      setActive={setActive}
    />
  ));
}

function guidesFor(container: ContainerId, moving: string[]): Guides {
  const { report } = useDesigner.getState();
  const siblings = containerItems(report, container) ?? [];
  const element = document.querySelector<HTMLElement>(`[data-container="${CSS.escape(container)}"]`);
  const scale = PX_PER_UM * useDesigner.getState().zoom;
  const size = { width: (element?.clientWidth ?? 0) / scale, height: (element?.clientHeight ?? 0) / scale };
  return guidesFrom(
    siblings.filter((i) => !moving.includes(i.name)),
    size,
  );
}

interface FrameProps {
  item: Item;
  container: ContainerId;
  scale: number;
  active: Active | null;
  setActive: (active: Active | null) => void;
}

const REACH_PX = 5;

function ItemFrame({ item, container, scale, active, setActive }: FrameProps) {
  const selected = useDesigner((s) => s.selection.items.includes(item.name));
  const alone = useDesigner((s) => s.selection.items.length === 1);
  const moving = active?.names.includes(item.name) ? active : null;
  const box = moving?.box ?? item;

  const startMove = useCallback(
    (e: ReactPointerEvent) => {
      if (e.button !== 0) return;
      e.stopPropagation();
      const state = useDesigner.getState();
      let names = state.selection.items;
      if (e.shiftKey || e.ctrlKey || e.metaKey) {
        toggleItem(item.name);
        return;
      }
      if (!names.includes(item.name)) {
        names = [item.name];
        select({ items: names });
      }
      const siblings = containerItems(state.report, container) ?? [];
      const together = names.filter((n) => siblings.some((i) => i.name === n));
      const guides = guidesFor(container, together);
      let moved = { dx: 0, dy: 0 };
      const at = (p: PointerEvent): Active => {
        const free = {
          ...item,
          x: item.x + (p.clientX - e.clientX) / scale,
          y: item.y + (p.clientY - e.clientY) / scale,
        };
        const snap = useDesigner.getState().snap && !p.altKey;
        const { box: b, lines } = snap
          ? snapMove(free, guides, REACH_PX / scale)
          : { box: free, lines: { x: null, y: null } };
        moved = { dx: Math.round(b.x - item.x), dy: Math.round(b.y - item.y) };
        return { ...moved, names: together, box: null, lines: { container, at: lines } };
      };
      followPointer(e, {
        move: (p) => setActive(at(p)),
        cancel: () => setActive(null),
        end: (p) => {
          at(p);
          setActive(null);
          drop(p, together, moved);
        },
      });
      const drop = (p: PointerEvent, all: string[], by: { dx: number; dy: number }) => {
        const target = targetAt(p.clientX, p.clientY, scale, all);
        const to = target?.container ?? container;
        edit((draft) => {
          for (const name of all) {
            const found = findItem(draft, name)?.item;
            if (!found) continue;
            if (to === container) {
              placeItem(draft, name, to, found.x + by.dx, found.y + by.dy);
            } else if (target) {
              // Keep the same spot under the pointer in the new container.
              const [grabX, grabY] = [(e.clientX - left(e)) / scale, (e.clientY - top(e)) / scale];
              const [x, y] = [target.x - grabX + found.x - item.x, target.y - grabY + found.y - item.y];
              const grid = useDesigner.getState().snap ? 1000 : 1;
              placeItem(draft, name, to, Math.round(x / grid) * grid, Math.round(y / grid) * grid);
            }
          }
        });
        announce(`${all.join(", ")} moved`);
      };
      const frame = (e.currentTarget as HTMLElement).closest("[data-item]")?.getBoundingClientRect();
      const left = (at: { clientX: number }) => frame?.left ?? at.clientX;
      const top = (at: { clientY: number }) => frame?.top ?? at.clientY;
    },
    [item, container, scale, setActive],
  );

  const startResize = (e: ReactPointerEvent, handle: Handle) => {
    if (e.button !== 0) return;
    e.stopPropagation();
    const guides = guidesFor(container, [item.name]);
    let result: Box = item;
    const at = (p: PointerEvent): Active => {
      const snap = useDesigner.getState().snap && !p.altKey;
      const { box: b, lines } = resize(
        item,
        handle,
        (p.clientX - e.clientX) / scale,
        (p.clientY - e.clientY) / scale,
        snap ? guides : null,
        REACH_PX / scale,
        item.type === "line",
      );
      result = b;
      return { dx: 0, dy: 0, names: [item.name], box: b, lines: { container, at: lines } };
    };
    followPointer(e, {
      move: (p) => setActive(at(p)),
      cancel: () => setActive(null),
      end: (p) => {
        at(p);
        setActive(null);
        const { x, y, width, height } = result;
        editItem(item.name, (draft) => Object.assign(draft, { x, y, width, height }));
      },
    });
  };

  const inner: ContainerId = `item:${item.name}`;
  const renderItem = useMemo(
    () =>
      function Child(child: Item, into: ContainerId) {
        return (
          <ItemFrame
            key={child.name}
            item={child}
            container={into}
            scale={scale}
            active={active}
            setActive={setActive}
          />
        );
      },
    [scale, active, setActive],
  );

  return (
    <div
      className={`d-item ${item.type} ${selected ? "selected" : ""} ${moving ? "moving" : ""}`}
      data-item={item.name}
      role="group"
      aria-label={`${item.name}${selected ? ", selected" : ""}`}
      tabIndex={0}
      style={{
        left: box.x * scale,
        top: box.y * scale,
        width: box.width * scale,
        height: box.height * scale,
        transform: moving && !moving.box ? `translate(${moving.dx * scale}px, ${moving.dy * scale}px)` : undefined,
      }}
      onPointerDown={startMove}
      onKeyDown={(e) => {
        if (e.key === "Enter" && e.target === e.currentTarget) select({ items: [item.name] });
      }}
    >
      {item.type === "tablix" ? (
        <TableView
          item={item}
          scale={scale}
          selected={selected}
          onMovePress={startMove}
          renderItem={(child) => {
            // Which cell holds it is known from the report, not from here.
            const owner = [...cellContainers(item)].find(([, list]) => list.some((i) => i.name === child.name));
            return renderItem(child, owner?.[0] ?? "body");
          }}
        />
      ) : (
        <KindView kind={item} scale={scale} container={inner} renderItem={(child) => renderItem(child, inner)} />
      )}
      {item.type === "rectangle" && active?.lines?.container === inner && (
        <Lines lines={active.lines.at} scale={scale} />
      )}
      {selected &&
        alone &&
        item.type !== "tablix" &&
        HANDLES.map((h) => (
          <div key={h} className={`d-handle ${h}`} onPointerDown={(e) => startResize(e, h)} />
        ))}
    </div>
  );
}

/** Follows the pointer while something new is dragged from a side panel. */
function DragGhost() {
  const { payload, x, y } = useDrag();
  if (!payload) return null;
  return (
    <div className="drag-ghost" style={{ left: x + 10, top: y + 10 }}>
      {payload.label}
    </div>
  );
}

function* cellContainers(item: Extract<Item, { type: "tablix" }>): Generator<[ContainerId, Item[]]> {
  const table = item.name;
  const { report } = useDesigner.getState();
  const refs = [
    { table, part: "corner" as const },
    ...item.rows.flatMap((r, row) => r.cells.map((_, column) => ({ table, part: "body" as const, row, column }))),
    ...(["rows", "columns"] as const).flatMap((part) =>
      memberPaths(part === "rows" ? item.row_groups : item.column_groups).map((path) => ({ table, part, path })),
    ),
  ];
  for (const ref of refs) {
    const id: ContainerId = `cell:${JSON.stringify(ref)}`;
    const list = containerItems(report, id);
    if (list) yield [id, list];
  }
}

function memberPaths(members: { children: unknown[] }[], parent: number[] = []): number[][] {
  return members.flatMap((m, i) => [
    [...parent, i],
    ...memberPaths(m.children as { children: unknown[] }[], [...parent, i]),
  ]);
}
