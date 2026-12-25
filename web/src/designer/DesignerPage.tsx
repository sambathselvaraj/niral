import { SegmentedControl, SegmentedControlItem } from "@astryxdesign/core/SegmentedControl";
import { MediaTheme } from "@astryxdesign/core/theme";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlignCenterHorizontal,
  AlignCenterVertical,
  AlignEndHorizontal,
  AlignEndVertical,
  AlignStartHorizontal,
  AlignStartVertical,
  ArrowLeft,
  BringToFront,
  Copy,
  Magnet,
  Redo2,
  SendToBack,
  Trash2,
  Undo2,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { type KeyboardEvent, useEffect, useState } from "react";
import { Link, useBlocker, useNavigate, useParams, useSearchParams } from "react-router";
import { api, errorText, problemText } from "../api";
import { Runner } from "../run/Runner";
import type { Opened, Problem, Prompt } from "../types";
import { Button, ConfirmDialog, DraftInput, Empty, ErrorNote, IconButton, useTitle } from "../ui";
import { announce, notify } from "../ui/announce";
import { selectAll, selectProblem } from "./actions";
import { Canvas } from "./Canvas";
import { useDialog } from "./dialogs";
import { type Alignment, alignItems, newReport, reorder } from "./model";
import { Properties } from "./Properties";
import { ReportDialogs } from "./ReportDialogs";
import { SidePanel } from "./SidePanel";
import {
  copySelection,
  deleteSelection,
  duplicateSelection,
  edit,
  isDirty,
  nudge,
  open,
  paste,
  redo,
  select,
  undo,
  useDesigner,
} from "./store";

export function DesignerPage() {
  const params = useParams();
  const id = params["id"] === "new" ? undefined : params["id"];
  const [search] = useSearchParams();
  const folder = search.get("folder") ?? "";
  const address = useDesigner((s) => s.address);
  const wanted = id ?? `new in ${folder}`;
  const stored = useQuery({
    queryKey: ["design", id],
    enabled: id !== undefined,
    queryFn: () => api.get<Opened>(`/reports/${id}`),
    // The copy being edited lives in the designer, not here.
    staleTime: Infinity,
    gcTime: 0,
  });

  useEffect(() => {
    // After its first save a new report moves to its own address and stays open.
    if (address === wanted) return;
    if (!id) open(wanted, newReport("New report"), { folderId: folder });
    else if (stored.data) {
      const { definition, folder_id, version, published_version } = stored.data;
      const from = { id, folderId: folder_id, baseVersion: version, publishedVersion: published_version };
      open(wanted, definition, from);
    }
  }, [address, wanted, id, folder, stored.data]);
  // Coming back later starts from what is stored.
  useEffect(() => () => useDesigner.setState({ address: null }), []);

  if (stored.error) {
    return (
      <main className="page">
        <Empty title="This report cannot be opened">
          <ErrorNote error={stored.error} />
          <Link to="/">Back to the reports</Link>
        </Empty>
      </main>
    );
  }
  if (address !== wanted) return <main className="page">Loading the report…</main>;
  return <Designer />;
}

const ZOOMS = [0.5, 0.75, 1, 1.25, 1.5, 2, 3];

function Designer() {
  const state = useDesigner();
  const { report, id, folderId, baseVersion, publishedVersion, selection, zoom, snap } = state;
  const dirty = isDirty(state);
  const [previewing, setPreviewing] = useState(false);
  const [busy, setBusy] = useState(false);
  const navigate = useNavigate();
  const queries = useQueryClient();
  useTitle(report.name);

  // Leaving with unsaved work asks first, inside the app and when closing the tab.
  const blocker = useBlocker(({ currentLocation, nextLocation }) => {
    return isDirty(useDesigner.getState()) && currentLocation.pathname !== nextLocation.pathname;
  });
  useEffect(() => {
    if (!dirty) return;
    const warn = (e: BeforeUnloadEvent) => e.preventDefault();
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty]);

  useEffect(() => {
    const abort = new AbortController();
    const timer = setTimeout(() => {
      api
        .post<Problem[]>("/draft/check", report, abort.signal)
        .then((problems) => useDesigner.setState({ problems }))
        // Being offline shows up when saving. It does not have to be repeated on every change.
        .catch(() => {});
    }, 600);
    return () => {
      clearTimeout(timer);
      abort.abort();
    };
  }, [report]);

  const save = async () => {
    setBusy(true);
    try {
      let version = 1;
      let reportId = id;
      if (reportId) {
        version = await api.put<number>(`/reports/${reportId}`, { base_version: baseVersion, definition: report });
      } else {
        reportId = await api.post<string>("/reports", { folder_id: folderId, definition: report });
      }
      useDesigner.setState({ address: reportId, id: reportId, baseVersion: version, saved: report });
      void queries.invalidateQueries({ queryKey: ["folder"] });
      if (!id) await navigate(`/design/${reportId}`, { replace: true });
      return { id: reportId, version };
    } catch (e) {
      notify(errorText(e), true);
      return null;
    } finally {
      setBusy(false);
    }
  };

  const publish = async () => {
    const at = dirty || !id ? await save() : { id, version: baseVersion };
    if (!at) return;
    try {
      await api.put(`/reports/${at.id}/published`, { version: at.version });
      useDesigner.setState({ publishedVersion: at.version });
      void queries.invalidateQueries({ queryKey: ["folder"] });
      notify("Published. Everyone with access to the folder can now run this version.");
    } catch (e) {
      notify(errorText(e), true);
    }
  };

  const saveAndSay = async () => {
    if (await save()) notify("Saved.");
  };

  const onKeyDown = (e: KeyboardEvent) => {
    const command = e.ctrlKey || e.metaKey;
    const key = e.key.toLowerCase();
    if (command && key === "s") {
      e.preventDefault();
      if (dirty && !busy) void saveAndSay();
      return;
    }
    if (previewing) return;
    const target = e.target as HTMLElement;
    if (target.closest("input, textarea, select, [contenteditable=true]")) return;
    const done = () => e.preventDefault();
    if (command) {
      const actions: Record<string, () => void> = {
        z: e.shiftKey ? redo : undo,
        y: redo,
        a: selectAll,
        d: duplicateSelection,
        v: () => paste(),
      };
      const action = actions[key];
      if (action) {
        done();
        action();
      } else if (key === "c" || key === "x") {
        // Text selected somewhere on the page is copied as usual.
        if (!window.getSelection()?.isCollapsed || copySelection() === 0) return;
        done();
        if (key === "x") deleteSelection();
        announce(key === "x" ? "Cut" : "Copied");
      }
      return;
    }
    // The view switch in the bar has its own use for the arrow keys.
    if (target.closest(".designer-bar")) return;
    if (key === "escape") {
      if (selection.cell) select({ items: [selection.cell.table] });
      else select({});
      return;
    }
    if (selection.items.length === 0 && !selection.cell) return;
    if (key === "delete" || key === "backspace") {
      done();
      deleteSelection();
      announce("Deleted");
      return;
    }
    const direction = { arrowleft: [-1, 0], arrowright: [1, 0], arrowup: [0, -1], arrowdown: [0, 1] }[key];
    if (!direction) return;
    done();
    if (selection.cell) {
      if (selection.cell.part !== "body") return;
      const next = {
        ...selection.cell,
        row: selection.cell.row + (direction[1] as number),
        column: selection.cell.column + (direction[0] as number),
      };
      const table = document.querySelector(`[data-cell="${CSS.escape(JSON.stringify(next))}"]`);
      if (table) {
        select({ cell: next });
        (table as HTMLElement).focus();
      }
      return;
    }
    const step = e.altKey ? 100 : e.shiftKey ? 5000 : 1000;
    nudge((direction[0] as number) * step, (direction[1] as number) * step);
  };

  const zoomBy = (by: number) => {
    const next = ZOOMS[ZOOMS.indexOf(zoom) + by];
    if (next) useDesigner.setState({ zoom: next });
  };
  return (
    <div className="designer" onKeyDown={onKeyDown}>
      <MediaTheme mode="dark">
        <header className="designer-bar">
          <IconButton label="Back to the reports" href={folderId ? `/folders/${folderId}` : "/"}>
            <ArrowLeft size={18} aria-hidden />
          </IconButton>
          <DraftInput
            className="report-name"
            aria-label="Name of the report"
            value={report.name}
            onCommit={(name) =>
              name.trim() &&
              edit((draft) => {
                draft.name = name.trim();
              })
            }
          />
          <span className="muted status">
            {dirty
              ? "Not saved"
              : publishedVersion === baseVersion
                ? "Published"
                : publishedVersion
                  ? "Saved, not yet published"
                  : "Saved"}
          </span>
          <SegmentedControl
            label="View"
            value={previewing ? "preview" : "design"}
            onChange={(v) => setPreviewing(v === "preview")}
          >
            <SegmentedControlItem value="design" label="Design" />
            <SegmentedControlItem value="preview" label="Preview" />
          </SegmentedControl>
          <Button onClick={() => void saveAndSay()} disabled={busy || !dirty}>
            Save
          </Button>
          <Button
            kind="primary"
            onClick={() => void publish()}
            disabled={busy || (!dirty && publishedVersion === baseVersion)}
          >
            Publish
          </Button>
        </header>
      </MediaTheme>
      {previewing ? (
        <Preview />
      ) : (
        <>
          <div className="tool-bar" role="toolbar" aria-label="Editing">
            <IconButton label="Undo (Ctrl+Z)" onClick={undo} disabled={state.past.length === 0}>
              <Undo2 size={18} aria-hidden />
            </IconButton>
            <IconButton label="Redo (Ctrl+Y)" onClick={redo} disabled={state.future.length === 0}>
              <Redo2 size={18} aria-hidden />
            </IconButton>
            <span className="gap" />
            <ItemTools />
            <span className="push" />
            <IconButton
              label="Snap to the grid and to other components"
              pressed={snap}
              onClick={() => useDesigner.setState({ snap: !snap })}
            >
              <Magnet size={18} aria-hidden />
            </IconButton>
            <IconButton label="Smaller" onClick={() => zoomBy(-1)} disabled={zoom === ZOOMS[0]}>
              <ZoomOut size={18} aria-hidden />
            </IconButton>
            <span>{Math.round(zoom * 100)}%</span>
            <IconButton label="Larger" onClick={() => zoomBy(1)} disabled={zoom === ZOOMS.at(-1)}>
              <ZoomIn size={18} aria-hidden />
            </IconButton>
          </div>
          <div className="workspace">
            <SidePanel />
            <main aria-label="Page">
              <Canvas />
              <Problems problems={state.problems} />
            </main>
            <aside className="property-panel" aria-label="Properties">
              <Properties />
            </aside>
          </div>
        </>
      )}
      <Dialogs />
      {blocker.state === "blocked" && (
        <ConfirmDialog
          title="Leave without saving?"
          action="Leave without saving"
          onConfirm={async () => blocker.proceed()}
          onClose={() => blocker.state === "blocked" && blocker.reset()}
        >
          <p>Your latest changes to {report.name} have not been saved.</p>
        </ConfirmDialog>
      )}
    </div>
  );
}

function Dialogs() {
  // A dialog left open must not greet the next report.
  useEffect(() => () => useDialog.setState({ request: null }), []);
  return <ReportDialogs />;
}

const ALIGNMENTS = [
  ["left", "Align left edges", AlignStartVertical],
  ["center", "Align centers", AlignCenterVertical],
  ["right", "Align right edges", AlignEndVertical],
  ["top", "Align top edges", AlignStartHorizontal],
  ["middle", "Align middles", AlignCenterHorizontal],
  ["bottom", "Align bottom edges", AlignEndHorizontal],
] as const satisfies readonly (readonly [Alignment, string, typeof Copy])[];

function ItemTools() {
  const { items, cell } = useDesigner((s) => s.selection);
  const some = items.length > 0;
  return (
    <>
      <IconButton label="Duplicate (Ctrl+D)" onClick={duplicateSelection} disabled={!some}>
        <Copy size={18} aria-hidden />
      </IconButton>
      <IconButton label={cell ? "Empty the cell" : "Delete"} onClick={deleteSelection} disabled={!some && !cell}>
        <Trash2 size={18} aria-hidden />
      </IconButton>
      <IconButton
        label="Bring to front"
        disabled={!some}
        onClick={() => edit((draft) => items.forEach((name) => reorder(draft, name, "front")))}
      >
        <BringToFront size={18} aria-hidden />
      </IconButton>
      <IconButton
        label="Send to back"
        disabled={!some}
        onClick={() => edit((draft) => items.forEach((name) => reorder(draft, name, "back")))}
      >
        <SendToBack size={18} aria-hidden />
      </IconButton>
      {items.length > 1 &&
        ALIGNMENTS.map(([how, label, Icon]) => (
          <IconButton key={how} label={label} onClick={() => edit((draft) => alignItems(draft, items, how))}>
            <Icon size={18} aria-hidden />
          </IconButton>
        ))}
    </>
  );
}

function Problems({ problems }: { problems: Problem[] }) {
  if (problems.length === 0) return null;
  return (
    <details className="problems">
      <summary>{problems.length === 1 ? "1 problem" : `${problems.length} problems`} to fix before publishing</summary>
      <ul>
        {problems.map((p, i) => (
          <li key={i}>
            <button type="button" onClick={() => selectProblem(p.component)}>
              {problemText(p)}
            </button>
          </li>
        ))}
      </ul>
    </details>
  );
}

/** Runs the report as it is on the screen, saved or not. */
function Preview() {
  const { report, id, values } = useDesigner.getState();
  const [definition] = useState(report);
  const body = { report_id: id, definition };
  return (
    <main className="preview" aria-label="Preview">
      <Runner
        name={report.name}
        promptsKey={["draft", id, definition]}
        loadPrompts={() => api.post<Prompt[]>("/draft/prompts", body)}
        begin={(params, format) => api.post<string>("/draft/runs", { ...body, params, format })}
        initial={values}
        onValues={(values) => useDesigner.setState({ values })}
      />
    </main>
  );
}
