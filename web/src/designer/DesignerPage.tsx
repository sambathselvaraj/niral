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
  Sparkles,
  Trash2,
  Undo2,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { Fragment, type KeyboardEvent, useEffect, useRef, useState } from "react";
import { Link, useBlocker, useNavigate, useParams, useSearchParams } from "react-router";
import { api, ApiError, errorText, problemText } from "../api";
import { Runner } from "../run/Runner";
import { canManage, useAi, useFolders, useKeepOpen } from "../session";
import type { Opened, Problem, Prompt } from "../types";
import { Button, ConfirmDialog, DraftInput, Empty, ErrorNote, IconButton, LoadingPage, useTitle } from "../ui";
import { announce, notify } from "../ui/announce";
import { noted, selectAll, selectProblem } from "./actions";
import { leave, useAssistant } from "./assistant";
import { AssistantPanel } from "./AssistantPanel";
import { Canvas } from "./Canvas";
import { DESIGN_SCRIPT } from "./designScript";
import { useDialog } from "./dialogs";
import { type Alignment, alignItems, newReport, reorder } from "./model";
import { Properties } from "./Properties";
import { ReportDialogs } from "./ReportDialogs";
import { LockedDesign, ScriptView } from "./ScriptView";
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
  const imported = search.has("imported");
  const wanted = id ?? `${imported ? "imported" : "new"} in ${folder}`;
  // After its first save a new report moves to its own address and stays open, with its history.
  const isOpen = useDesigner((s) => s.address === wanted || (s.address !== null && id !== undefined && s.id === id));
  const stored = useQuery({
    queryKey: ["design", id],
    enabled: id !== undefined,
    queryFn: () => api.get<Opened>(`/reports/${id}`),
    // The copy being edited lives in the designer, not here.
    staleTime: Infinity,
    gcTime: 0,
  });

  useEffect(() => {
    if (isOpen) {
      useDesigner.setState({ address: wanted });
      return;
    }
    if (!id) {
      // Gone after the page was loaded again, because it was never saved.
      const from = imported ? useDesigner.getState().imported : null;
      open(wanted, from?.report ?? newReport("New report"), { folderId: folder, notes: from?.notes ?? [] });
    } else if (stored.data) {
      const { definition, folder_id, version, published_version } = stored.data;
      const from = { id, folderId: folder_id, baseVersion: version, publishedVersion: published_version };
      open(wanted, definition, from);
    }
  }, [isOpen, wanted, id, folder, imported, stored.data]);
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
  if (!isOpen) return <LoadingPage>Loading the report…</LoadingPage>;
  return <Designer />;
}

type View = "design" | "script" | "preview";

const ZOOMS = [0.5, 0.75, 1, 1.25, 1.5, 2, 3];

function Designer() {
  const state = useDesigner();
  const { report, id, folderId, baseVersion, publishedVersion, selection, zoom, snap } = state;
  const dirty = isDirty(state);
  useKeepOpen(dirty);
  const scripted = report.design !== undefined;
  const [view, setView] = useState<View>(scripted ? "script" : "design");
  const [saving, setSaving] = useState(false);
  const ai = useAi();
  const assistant = useAssistant();
  // The report must stay as the assistant knows it until it is done.
  const working = assistant.stop !== null;
  const busy = saving || working;
  useEffect(() => leave, []);
  // A script the assistant wrote can only be seen in the preview.
  const wasScripted = useRef(scripted);
  useEffect(() => {
    if (scripted && !wasScripted.current && working) setView((v) => (v === "design" ? "preview" : v));
    wasScripted.current = scripted;
  }, [scripted, working]);
  const navigate = useNavigate();
  const queries = useQueryClient();
  useTitle(report.name);
  const folders = useFolders();
  const manage = canManage(folders.data?.find((f) => f.id === folderId));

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
        .catch((e: unknown) => {
          // Being offline shows up when saving. It does not have to be repeated on every change.
          if (report.design === undefined || !(e instanceof ApiError) || e.status !== 422) return;
          useDesigner.setState({ problems: [{ component: DESIGN_SCRIPT, message: e.message, line: 0, column: 0 }] });
        });
    }, 600);
    return () => {
      clearTimeout(timer);
      abort.abort();
    };
  }, [report]);

  const save = async () => {
    setSaving(true);
    try {
      let version = 1;
      let reportId = id;
      if (reportId) {
        version = await api.put<number>(`/reports/${reportId}`, { base_version: baseVersion, definition: report });
      } else {
        reportId = await api.post<string>("/reports", { folder_id: folderId, definition: report });
      }
      useDesigner.setState({ id: reportId, baseVersion: version, saved: report });
      void queries.invalidateQueries({ queryKey: ["folder"] });
      if (!id) await navigate(`/design/${reportId}`, { replace: true });
      return { id: reportId, version };
    } catch (e) {
      notify(errorText(e), true);
      return null;
    } finally {
      setSaving(false);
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
    // Everything else is about the page, which must not change while it is out of sight.
    if (view !== "design" || scripted || working) return;
    const target = e.target as HTMLElement;
    if (target.closest(".assistant")) return;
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
            disabled={working}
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
          <SegmentedControl label="View" value={view} onChange={(v) => setView(v as View)}>
            <SegmentedControlItem value="design" label="Design" />
            <SegmentedControlItem value="script" label="Script" />
            <SegmentedControlItem value="preview" label="Preview" />
          </SegmentedControl>
          {ai.data?.assistant && (
            <Button
              icon={<Sparkles size={16} aria-hidden />}
              pressed={assistant.open}
              onClick={() => useAssistant.setState({ open: !assistant.open })}
            >
              Assistant
            </Button>
          )}
          <Button onClick={() => void saveAndSay()} disabled={busy || !dirty}>
            Save
          </Button>
          {manage && (
            <Button
              kind="primary"
              onClick={() => void publish()}
              disabled={busy || (!dirty && publishedVersion === baseVersion)}
            >
              Publish
            </Button>
          )}
        </header>
      </MediaTheme>
      <div className="designer-body">
        <div className="designer-view" inert={working}>
          {view === "preview" ? (
            // It keeps the report it started with, so changes from the panel need a new one.
            <Preview key={assistant.changes} />
          ) : view === "script" ? (
            <ScriptView />
          ) : scripted ? (
            <LockedDesign onOpenScript={() => setView("script")} />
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
                  <Notes />
                </main>
                <aside className="property-panel" aria-label="Properties">
                  <Properties />
                </aside>
              </div>
            </>
          )}
        </div>
        {assistant.open && ai.data?.assistant && <AssistantPanel />}
      </div>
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

/** What an import from SSRS left to do. Kept until the designer is closed. */
function Notes() {
  const { notes, report } = useDesigner();
  if (notes.length === 0) return null;
  const tasks = notes.filter((n) => n.must_fix).length;
  const checks = notes.length - tasks;
  const counts = [tasks && `${tasks} to do`, checks && `${checks} to check`].filter(Boolean).join(", ");
  const list = notes.map((n) => {
    const parts = [
      n.must_fix ? "To do" : "To check",
      n.items.join(", "),
      n.message,
      n.original && `In SSRS: ${n.original}`,
    ];
    return parts.filter(Boolean).join("\n");
  });
  const saveList = () => {
    const link = document.createElement("a");
    link.href = URL.createObjectURL(new Blob([list.join("\n\n")], { type: "text/plain" }));
    link.download = `${report.name} - import notes.txt`;
    link.click();
    URL.revokeObjectURL(link.href);
  };
  return (
    <details className="problems notes" open>
      <summary>Imported from SSRS: {counts}</summary>
      <p className="muted">
        This list is gone once you leave the designer.{" "}
        <button type="button" className="link" onClick={saveList}>
          Save it as a file
        </button>
      </p>
      <ul>
        {notes.map((n, i) => (
          <li key={i}>
            <span>
              <strong>{n.must_fix ? "To do" : "To check"}:</strong> {n.message}
            </span>
            {n.original && <code>{n.original}</code>}
            {n.items.length > 0 && (
              <span className="muted">
                {n.items.slice(0, 12).map((name, at) => {
                  const go = noted(report, name);
                  return (
                    <Fragment key={at}>
                      {at > 0 && ", "}
                      {go ? (
                        <button type="button" className="link" onClick={go}>
                          {name}
                        </button>
                      ) : (
                        name
                      )}
                    </Fragment>
                  );
                })}
                {n.items.length > 12 && ` and ${n.items.length - 12} more`}
              </span>
            )}
          </li>
        ))}
      </ul>
    </details>
  );
}

/** Runs the report as it is on the screen, saved or not. */
function Preview() {
  const { report, id, values } = useDesigner.getState();
  const [body] = useState({ report_id: id, definition: report });
  return (
    <main className="preview" aria-label="Preview">
      <Runner
        name={report.name}
        promptsKey={["draft", body]}
        loadPrompts={(params) => api.post<Prompt[]>("/draft/prompts", { ...body, params })}
        begin={(params, format) => api.post<string>("/draft/runs", { ...body, params, format })}
        outline={{ path: "/draft/outline", body }}
        initial={values}
        onValues={(values) => useDesigner.setState({ values })}
      />
    </main>
  );
}
