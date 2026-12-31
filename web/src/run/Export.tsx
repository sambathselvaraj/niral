import { useEffect, useRef, useState } from "react";
import { errorText, problemText, sentence } from "../api";
import type { OutputFormat, Run } from "../types";
import { Button } from "../ui";
import { notify } from "../ui/announce";
import { saveFile } from "./save";
import { useRun } from "./useRun";

export const FORMATS: Record<OutputFormat, string> = { pdf: "PDF", xlsx: "Excel", csv: "CSV" };

interface Props {
  name: string;
  begin: (format: OutputFormat) => Promise<string>;
}

/** Buttons that run the report again as a spreadsheet and save the file when it is ready. */
export function Export({ name, begin }: Props) {
  const { run, busy, error, start, cancel } = useRun();
  const [format, setFormat] = useState<OutputFormat>("xlsx");

  const reported = useRef<unknown>(null);
  useEffect(() => {
    if (error && reported.current !== error) {
      reported.current = error;
      notify(errorText(error), true);
    }
    if (!run || busy || reported.current === run.id) return;
    reported.current = run.id;
    if (run.status === "done") save(run, name).catch((e: unknown) => notify(errorText(e), true));
    else if (run.status === "failed") notify(failure(run), true);
  }, [run, busy, error, name]);

  if (busy) {
    return (
      <span role="status">
        Making the {FORMATS[format]} file… <Button onClick={cancel}>Stop</Button>
      </span>
    );
  }
  return (["xlsx", "csv"] as const).map((f) => (
    <Button
      key={f}
      label={`Download tables as ${FORMATS[f]}`}
      onClick={() => {
        setFormat(f);
        start(() => begin(f));
      }}
    >
      {FORMATS[f]}
    </Button>
  ));
}

async function save(run: Run, name: string) {
  const file = `${name}.${run.format}`;
  await saveFile(run.id, file);
  notify(`${file} was saved`);
  // These stay until dismissed, because they can mean that a value looks different.
  for (const w of run.warnings) notify(`${w.component ? `${w.component}: ` : ""}${w.message}`, true);
}

function failure(run: Run) {
  return [sentence(run.error ?? "the file could not be made"), ...run.problems.map(problemText)].join(" ");
}
