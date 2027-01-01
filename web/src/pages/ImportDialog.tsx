import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useNavigate } from "react-router";
import { api } from "../api";
import { newReport } from "../designer/model";
import { useDesigner } from "../designer/store";
import type { ConnectionEntry, DataSource, Imported } from "../types";
import { Button, Dialog, ErrorNote, Field, Select } from "../ui";

const PROVIDERS: Record<string, string> = {
  SQL: "SQL Server",
  SQLAZURE: "Azure SQL",
  ORACLE: "Oracle",
  OLEDB: "OLE DB",
  "OLEDB-MD": "Analysis Services",
};

/** Same name on both sides, which is common when somebody moves over. */
const sameName = (connections: ConnectionEntry[], source: DataSource) =>
  connections.find((c) => c.name.toLowerCase() === source.name.toLowerCase())?.id ?? "";

/** Asks what is not in a report from SSRS, then opens it in the designer. */
export function ImportDialog({
  imported: { report, data_sources, missing, notes },
  folderId,
  onClose,
}: {
  imported: Imported;
  folderId: string;
  onClose: () => void;
}) {
  const navigate = useNavigate();
  const [chosen, setChosen] = useState<Record<string, string>>({});
  const connections = useQuery({
    queryKey: ["connections"],
    queryFn: () => api.get<ConnectionEntry[]>("/connections"),
  });
  const list = connections.data ?? [];
  const choice = (source: DataSource) => chosen[source.name] ?? sameName(list, source);
  const tasks = notes.filter((n) => n.must_fix).length;
  const checks = notes.length - tasks;

  const start = () => {
    const of = new Map(data_sources.flatMap((s) => s.datasets.map((d) => [d, choice(s)] as const)));
    const datasets = report.datasets.map((d) =>
      d.source?.type === "query" ? { ...d, source: { ...d.source, connection: of.get(d.name) ?? "" } } : d,
    );
    // The file does not name a time zone.
    const locale = { ...report.locale, time_zone: newReport("").locale.time_zone };
    useDesigner.setState({ imported: { report: { ...report, datasets, locale }, notes } });
    void navigate(`/design/new?folder=${folderId}&imported`);
  };

  return (
    <Dialog
      title={`Import ${report.name}`}
      onClose={onClose}
      onSubmit={start}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" kind="primary" disabled={connections.isPending}>
            Open in the designer
          </Button>
        </>
      }
    >
      <p>
        {tasks > 0
          ? `${tasks === 1 ? "1 thing needs" : `${tasks} things need`} your attention before the report is complete.`
          : checks > 0
            ? `Everything was converted, but ${checks === 1 ? "1 thing" : `${checks} things`} may differ from the original.`
            : "Everything was converted. Compare the result with the original before you publish it."}{" "}
        {notes.length > 0 && "The designer shows the list. "}
        Nothing is saved yet.
      </p>
      {missing.length > 0 && (
        <p>
          The report uses {missing.length === 1 ? "a shared dataset" : "shared datasets"} from {missing.join(", ")}. If you have{" "}
          {missing.length === 1 ? "that file" : "those files"}, cancel, and choose {missing.length === 1 ? "it" : "them"}{" "}
          together with the report.
        </p>
      )}
      {data_sources.map((s) => (
        <Field
          key={s.name}
          label={`Connection for ${s.name || "the data"}`}
          hint={`${PROVIDERS[s.provider.toUpperCase()] ?? (s.provider || "Shared data source")}, used by ${s.datasets.join(", ")}`}
        >
          {(ids) => (
            <Select
              {...ids}
              value={choice(s)}
              options={[["", "Choose later"], ...list.map((c) => [c.id, c.name] as const)]}
              onChange={(id) => setChosen({ ...chosen, [s.name]: id })}
            />
          )}
        </Field>
      ))}
      <ErrorNote error={connections.error} />
    </Dialog>
  );
}
