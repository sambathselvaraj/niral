import { useQuery } from "@tanstack/react-query";
import { Redo2, Undo2 } from "lucide-react";
import { type ReactNode, useMemo, useRef, useState } from "react";
import { api, problemText } from "../api";
import { canWriteCode, useUser } from "../session";
import type { ConnectionEntry, Contents } from "../types";
import { Button, ConfirmDialog, Empty, ErrorNote, IconButton, Loader, Loading } from "../ui";
import { CodeEditor, type Insert, type Suggestion } from "../ui/CodeEditor";
import {
  DESIGN_SCRIPT,
  designSuggestions,
  imageSnippet,
  lineFor,
  querySnippet,
  sharedSnippet,
  subreportSnippet,
  snippets,
  takeOver,
  turnBack,
} from "./designScript";
import { scriptFunctions } from "./ExpressionDialog";
import { declaredNames } from "./model";
import { edit, loadFields, redo, undo, useDesigner } from "./store";

const NO_CODE = "Your account may not write code. Ask an administrator.";

/** The whole report as a script: written for a designed one, and edited here for a scripted one. */
export function ScriptView() {
  const { report, past, future } = useDesigner();
  const canCode = canWriteCode(useUser());
  const [asking, setAsking] = useState(false);
  const scripted = report.design !== undefined;
  const generated = useQuery({
    queryKey: ["design-script", report],
    enabled: !scripted,
    queryFn: () => api.post<string>("/draft/script", report),
    staleTime: Infinity,
    gcTime: 0,
  });
  return (
    <>
      <div className="tool-bar" role="toolbar" aria-label="Script">
        <IconButton label="Undo" onClick={undo} disabled={past.length === 0}>
          <Undo2 size={18} aria-hidden />
        </IconButton>
        <IconButton label="Redo" onClick={redo} disabled={future.length === 0}>
          <Redo2 size={18} aria-hidden />
        </IconButton>
        <span className="gap" />
        <span className="muted">
          {scripted
            ? canCode
              ? "This script makes the report."
              : `This script makes the report. ${NO_CODE}`
            : `This script makes the same report as the design, and follows every change to it.${canCode ? "" : ` ${NO_CODE}`}`}
        </span>
        <span className="push" />
        <Button kind="quiet" href="/help#design-scripts" target="_blank" hint="Opens in a new tab">
          Help
        </Button>
        {!scripted && canCode && (
          <>
            <Button onClick={() => setAsking(true)} disabled={!generated.data}>
              Edit as script
            </Button>
          </>
        )}
      </div>
      {scripted ? (
        <ScriptEditor canCode={canCode} />
      ) : (
        <main className="script-view" aria-label="Script">
          <ErrorNote error={generated.error} />
          {generated.isPending && (
            <div className="run-state" role="status">
              <Loader size={56} />
              <p>Writing the script…</p>
            </div>
          )}
          {generated.data !== undefined && (
            <CodeEditor value={generated.data} language="script" label="Script of the report" readOnly />
          )}
        </main>
      )}
      {asking && (
        <ConfirmDialog
          title="Edit this report as a script?"
          action="Edit as script"
          onConfirm={async () => takeOver(generated.data ?? "")}
          onClose={() => setAsking(false)}
        >
          <p>From then on the script makes this report, and drag and drop is turned off for it.</p>
          <p>
            You can turn the report back into drag and drop later. That keeps what the script made, but not its loops
            and conditions.
          </p>
        </ConfirmDialog>
      )}
    </>
  );
}

function ScriptEditor({ canCode }: { canCode: boolean }) {
  const { report, problems, fields } = useDesigner();
  const editor = useRef<{ insert: Insert; goTo: (line: number, column: number) => void } | null>(null);
  const design = report.design ?? "";
  const suggestions = useMemo(
    () => [
      ...designSuggestions(report),
      ...scriptFunctions(design),
      ...Object.entries(fields).flatMap(([dataset, list]) =>
        list.map((f) => ({ label: f.name, detail: `field of ${dataset}` })),
      ),
    ],
    [report, design, fields],
  );
  const own = useMemo(() => problems.filter((p) => p.component === DESIGN_SCRIPT && p.line > 0), [problems]);
  return (
    <div className={`script-workspace ${canCode ? "" : "plain"}`}>
      <main className="script-view" aria-label="Script">
        <CodeEditor
          value={design}
          onChange={(text) =>
            edit((draft) => {
              draft.design = text;
            }, "design")
          }
          language="script"
          label="Script of the report"
          readOnly={!canCode}
          suggestions={suggestions}
          problems={own}
          onReady={(insert, goTo) => (editor.current = { insert, goTo })}
        />
        {problems.length > 0 && (
          <details className="problems" open>
            <summary>{problems.length === 1 ? "1 problem" : `${problems.length} problems`} to fix</summary>
            <ul>
              {problems.map((p, i) => (
                <li key={i}>
                  <button type="button" onClick={() => editor.current?.goTo(p.line, p.column)}>
                    {problemText({ ...p, component: p.component === DESIGN_SCRIPT ? "" : p.component })}
                  </button>
                </li>
              ))}
            </ul>
          </details>
        )}
      </main>
      {canCode && <Pieces onInsert={(...piece) => editor.current?.insert(...piece)} />}
    </div>
  );
}

/** What can be put into the script with a click. */
function Pieces({ onInsert }: { onInsert: Insert }) {
  const { report, fields, fieldErrors, folderId } = useDesigner();
  const { datasets } = declaredNames(report);
  const connections = useQuery({
    queryKey: ["connections"],
    queryFn: () => api.get<ConnectionEntry[]>("/connections"),
  });
  const contents = useQuery({
    queryKey: ["folder", folderId],
    enabled: folderId !== "",
    queryFn: () => api.get<Contents>(`/folders/${folderId}`),
  });
  const first = datasets[0] ?? "Typed";
  const insertable = ({ label, detail, insert }: Suggestion) => (
    <button
      key={label}
      type="button"
      title={detail}
      onClick={() => (insert ? onInsert(insert, (code, line) => lineFor(insert, code, line)) : onInsert(label))}
    >
      {label}
    </button>
  );
  const group = (name: string, children: ReactNode[], open = true) =>
    children.length > 0 && (
      <details key={name} open={open}>
        <summary>{name}</summary>
        {children}
      </details>
    );
  return (
    <aside className="snippets property-panel" aria-label="Insert into the script">
      {snippets(first, fields[first]?.[0]?.name ?? "city").map(([name, list]) => group(name, list.map(insertable)))}
      {datasets.map((name) => (
        <details key={name} onToggle={(e) => e.currentTarget.open && !fields[name] && void loadFields(name)}>
          <summary>Fields of {name}</summary>
          {fieldErrors[name] && <p className="error-note">{fieldErrors[name]}</p>}
          {!fields[name] && !fieldErrors[name] && <Loading>Loading fields…</Loading>}
          {fields[name]?.map((f) => insertable({ label: f.name }))}
        </details>
      ))}
      {group(
        "Query on a connection",
        (connections.data ?? []).map((c) => insertable({ label: c.name, insert: querySnippet(c.id) })),
        false,
      )}
      {group(
        "Shared datasets of this folder",
        (contents.data?.datasets ?? []).map((d) => insertable({ label: d.name, insert: sharedSnippet(d.name, d.id) })),
        false,
      )}
      {group(
        "Images of this folder",
        (contents.data?.files ?? [])
          .filter((f) => f.kind === "image")
          .map((f) => insertable({ label: f.name, insert: imageSnippet(f.id) })),
        false,
      )}
      {group(
        "Published reports of this folder",
        (contents.data?.reports ?? [])
          .filter((r) => r.published_version !== null)
          .map((r) => insertable({ label: r.name, insert: subreportSnippet(r.id) })),
        false,
      )}
    </aside>
  );
}

/** Shown in place of the page of a report that is made by a script. */
export function LockedDesign({ onOpenScript }: { onOpenScript: () => void }) {
  const canCode = canWriteCode(useUser());
  const [asking, setAsking] = useState(false);
  return (
    <main className="page">
      <Empty title="This report is made by a script">
        <p>Drag and drop is turned off, because the script decides what is on the page each time it runs.</p>
        <Button kind="primary" onClick={onOpenScript}>
          Open the script
        </Button>
        {canCode && <Button onClick={() => setAsking(true)}>Turn back into drag and drop</Button>}
      </Empty>
      {asking && (
        <ConfirmDialog
          title="Turn back into drag and drop?"
          action="Turn back"
          onConfirm={turnBack}
          onClose={() => setAsking(false)}
        >
          <p>
            The script runs once more, with the values of your last preview, and you go on with what it makes. Its loops
            and conditions are lost, and text it took from the rows no longer changes with them.
          </p>
          <p>You can undo this until you leave the designer.</p>
        </ConfirmDialog>
      )}
    </main>
  );
}
