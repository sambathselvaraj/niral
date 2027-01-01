// A report inside this one: which one, and what goes to its parameters.
import { useQuery } from "@tanstack/react-query";
import { FileText, Trash2 } from "lucide-react";
import { useState } from "react";
import { api, ApiError } from "../api";
import { useFolders } from "../session";
import type { AsSubreport, Contents, ItemKind, Report, Takes } from "../types";
import { ErrorNote, IconButton, Loading, Select } from "../ui";
import { TYPE_NAMES } from "./actions";
import { ExpressionText, Prop } from "./controls";
import type { SubreportKind } from "./model";
import { edit, useDesigner } from "./store";

function useInner(id: string) {
  return useQuery({
    queryKey: ["as-subreport", id],
    enabled: id !== "",
    queryFn: () => api.get<AsSubreport>(`/reports/${id}/as-subreport`),
    retry: false,
  });
}

/** Stands in for the report on the page of the designer. */
export function SubreportView({ id }: { id: string }) {
  const inner = useInner(id);
  const text = !id ? "Choose a report" : inner.isError ? "A report you cannot open" : (inner.data?.name ?? "Report");
  return (
    <div className="d-placeholder">
      <FileText size={16} aria-hidden />
      <span>{text}</span>
    </div>
  );
}

/** Without a value, the other report uses its own. */
function forget(kind: SubreportKind, key: string) {
  kind.parameters = Object.fromEntries(Object.entries(kind.parameters).filter(([name]) => name !== key));
}

interface Props {
  kind: SubreportKind;
  dataset: string | undefined;
  change: (draft: Report, fn: (kind: ItemKind) => void) => void;
}

export function SubreportProperties({ kind, dataset, change }: Props) {
  const inner = useInner(kind.report);
  const apply = (draft: Report, fn: (kind: SubreportKind) => void) =>
    change(draft, (k) => k.type === "subreport" && fn(k));
  return (
    <>
      <Chooser
        // Starts in the folder of the report that was chosen, once that is known.
        key={inner.data?.folder_id ?? ""}
        report={kind.report}
        name={inner.data?.name}
        start={inner.data?.folder_id}
        onChange={(id) => edit((draft) => apply(draft, (k) => (k.report = id)))}
      />
      {inner.isLoading && <Loading>Loading its parameters…</Loading>}
      {inner.error && (
        <ErrorNote
          error={
            inner.error instanceof ApiError && inner.error.status === 404
              ? new Error("This report is not published, or you have no access to it.")
              : inner.error
          }
        />
      )}
      <Values kind={kind} takes={inner.data?.parameters} dataset={dataset} apply={apply} />
      <p className="muted">
        The published version is shown. Everybody who can run this report sees it too, even without access to the other
        one.
      </p>
    </>
  );
}

function Chooser({
  report,
  name,
  start,
  onChange,
}: {
  report: string;
  name: string | undefined;
  start: string | undefined;
  onChange: (id: string) => void;
}) {
  const { folderId, id: self } = useDesigner();
  const folders = useFolders();
  const [folder, setFolder] = useState(start ?? folderId);
  const contents = useQuery({
    queryKey: ["folder", folder],
    enabled: folder !== "",
    queryFn: () => api.get<Contents>(`/folders/${folder}`),
  });
  const reports = (contents.data?.reports ?? []).filter((r) => r.published_version !== null && r.id !== self);
  const elsewhere = report !== "" && !reports.some((r) => r.id === report);
  return (
    <>
      <Prop label="Folder">
        {(id) => (
          <Select
            id={id}
            value={folder}
            options={(folders.data ?? []).map((f) => [f.id, f.name] as const)}
            onChange={setFolder}
          />
        )}
      </Prop>
      <Prop label="Report">
        {(id) => (
          <select id={id} value={report} onChange={(e) => e.target.value && onChange(e.target.value)}>
            <option value="">{reports.length || elsewhere ? "Choose…" : "Nothing published here"}</option>
            {elsewhere && <option value={report}>{name ?? "As chosen before"}</option>}
            {reports.map((r) => (
              <option key={r.id} value={r.id}>
                {r.name}
              </option>
            ))}
          </select>
        )}
      </Prop>
    </>
  );
}

function Values({
  kind,
  takes,
  dataset,
  apply,
}: {
  kind: SubreportKind;
  /** Unknown while it is loading, and if this person may not see the report. */
  takes: Takes[] | undefined;
  dataset: string | undefined;
  apply: (draft: Report, fn: (kind: SubreportKind) => void) => void;
}) {
  const given = Object.keys(kind.parameters);
  // The server does not tell upper from lower case either.
  const keyOf = (name: string) => given.find((key) => key.toLowerCase() === name.toLowerCase()) ?? name;
  const known = (takes ?? []).map((t) => ({ ...t, key: keyOf(t.name) }));
  const others = given.filter((key) => !known.some((t) => t.key === key));
  if (known.length + others.length === 0) {
    return takes ? <p className="muted">It has no parameters.</p> : null;
  }
  const control = (key: string, label: string, placeholder: string) => {
    const set = (draft: Report, value: string) =>
      apply(draft, (k) => {
        if (value) k.parameters[key] = value;
        else forget(k, key);
      });
    return (
      <ExpressionText
        label={label}
        value={kind.parameters[key] ?? ""}
        placeholder={placeholder}
        dataset={dataset}
        apply={set}
        onChange={(value) => edit((draft) => set(draft, value))}
      />
    );
  };
  return (
    <fieldset className="group-box">
      <legend>Values for its parameters</legend>
      {known.map((t) => (
        <div key={t.key} title={`${TYPE_NAMES[t.type]}${t.multi ? ", several" : ""}`}>
          {control(t.key, t.hidden ? `${t.label} (hidden)` : t.label, t.needed ? "Needed" : "Its own value")}
        </div>
      ))}
      {others.map((key) => (
        <div key={key}>
          {control(key, key, "")}
          {takes && (
            <div className="row">
              <span className="muted">The report has no such parameter, or you may not set it.</span>
              <IconButton
                label={`Remove ${key}`}
                onClick={() => edit((draft) => apply(draft, (k) => forget(k, key)))}
              >
                <Trash2 size={14} aria-hidden />
              </IconButton>
            </div>
          )}
        </div>
      ))}
    </fieldset>
  );
}
