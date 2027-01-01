import { useQuery } from "@tanstack/react-query";
import { Download } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { errorText, isVisitor, problemText, sentence } from "../api";
import type { OutputFormat } from "../types";
import { Button, ErrorNote, Loader } from "../ui";
import { notify } from "../ui/announce";
import { Export } from "./Export";
import { type LoadPrompts, ParamForm, type Values } from "./ParamForm";
import { PdfView } from "./PdfView";
import { saveFile } from "./save";
import { useRun } from "./useRun";

interface Props {
  name: string;
  /** Changes when the prompts have to be asked for again. */
  promptsKey: unknown[];
  /** Gets what has been entered so far, as choices can depend on it. */
  loadPrompts: LoadPrompts;
  begin: (values: Values, format: OutputFormat) => Promise<string>;
  initial?: Values | undefined;
  onValues?: (values: Values) => void;
  /** Where the API has the pages with placeholders, to show until the report is run. */
  outline?: { path: string; body?: unknown };
}

/** Asks for the parameters, runs the report and shows its pages. */
export function Runner({ name, promptsKey, loadPrompts, begin, initial, onValues, outline }: Props) {
  const load = async (entered: Values) => (await loadPrompts(entered)).filter((p) => !p.hidden);
  const prompts = useQuery({
    queryKey: ["prompts", ...promptsKey],
    queryFn: () => load(initial ?? {}),
    gcTime: 0,
  });
  const { run, busy, error, start, cancel } = useRun();
  // An export has to match the pages on screen, whatever has been typed into the form since.
  const [shown, setShown] = useState<Values>({});
  const go = (values: Values) => {
    onValues?.(values);
    setShown(values);
    start(() => begin(values, "pdf"));
  };

  // Without questions to answer there is nothing to wait for.
  const started = useRef(false);
  const latest = useRef(go);
  useEffect(() => {
    latest.current = go;
  });
  useEffect(() => {
    if (started.current || prompts.data?.length !== 0) return;
    started.current = true;
    latest.current({});
  }, [prompts.data]);

  const asks = (prompts.data?.length ?? 0) > 0;
  const waiting = asks && !busy && !run && !error;
  const invitation = (
    <div className="run-state" role="status">
      <p>Fill in the values and run the report.</p>
    </div>
  );
  return (
    <div className={`runner ${asks ? "" : "plain"}`}>
      {asks && prompts.data && (
        <aside aria-label="Parameters">
          <ParamForm prompts={prompts.data} load={load} initial={initial} busy={busy} onRun={go} />
        </aside>
      )}
      <section aria-label="Result" aria-busy={busy}>
        {run?.status === "done" ? (
          <PdfView
            key={run.id}
            path={`/runs/${run.id}/file`}
            label={`Pages of ${name}`}
            exports={
              <>
                {isVisitor() ? (
                  <Button
                    icon={<Download size={16} aria-hidden />}
                    onClick={() =>
                      void saveFile(run.id, `${name}.pdf`).catch((e: unknown) => notify(errorText(e), true))
                    }
                  >
                    PDF
                  </Button>
                ) : (
                  <Button
                    href={`/api/runs/${run.id}/file`}
                    download={`${name}.pdf`}
                    icon={<Download size={16} aria-hidden />}
                  >
                    PDF
                  </Button>
                )}
                <Export name={name} begin={(format) => begin(shown, format)} />
              </>
            }
          >
            {!asks && <Button onClick={() => go({})}>Run again</Button>}
          </PdfView>
        ) : waiting && outline ? (
          <PdfView
            path={outline.path}
            body={outline.body}
            label={`Layout of ${name}, with placeholders`}
            note={
              <p className="outline-note" role="status">
                <strong>Layout only.</strong> Names in [brackets] stand in for your data, and charts are examples. Fill
                in the values and run the report to see the real pages.
              </p>
            }
            otherwise={invitation}
          />
        ) : waiting ? (
          invitation
        ) : (
          <div className="run-state" role="status">
            {prompts.isPending && (
              <>
                <Loader size={56} />
                <p>Loading the report…</p>
              </>
            )}
            {busy && (
              <>
                <Loader size={56} />
                <p>{run?.status === "running" ? "Making the pages…" : "Waiting to start…"}</p>
                <Button onClick={cancel}>Stop</Button>
              </>
            )}
            {run?.status === "cancelled" && <p>The run was stopped.</p>}
            <ErrorNote error={prompts.error ?? error} />
            {run?.status === "failed" && (
              <div className="error-note stack tight">
                <p>{sentence(run.error ?? "the report could not be made")}</p>
                {run.problems.length > 0 && (
                  <ul>
                    {run.problems.map((p, i) => (
                      <li key={i}>{problemText(p)}</li>
                    ))}
                  </ul>
                )}
              </div>
            )}
            {!busy && !asks && prompts.isSuccess && <Button onClick={() => go({})}>Run again</Button>}
          </div>
        )}
        {run?.status === "done" && run.warnings.length > 0 && (
          <details className="warnings" open>
            <summary>{run.warnings.length === 1 ? "1 warning" : `${run.warnings.length} warnings`}</summary>
            <ul>
              {run.warnings.map((w, i) => (
                <li key={i}>
                  {w.component ? `${w.component}: ` : ""}
                  {w.message}
                  {w.count > 1 ? ` (${w.count} times)` : ""}
                </li>
              ))}
            </ul>
          </details>
        )}
      </section>
    </div>
  );
}
