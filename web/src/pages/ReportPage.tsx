import { useQuery } from "@tanstack/react-query";
import { useParams } from "react-router";
import { api } from "../api";
import { Runner } from "../run/Runner";
import { useFolders } from "../session";
import type { Contents, Prompt } from "../types";
import { useTitle } from "../ui";

/** Runs the published version of a report. */
export function ReportPage() {
  const { id = "" } = useParams();
  const folders = useFolders();
  // People who can only run reports cannot open the definition, so the name comes from the folder.
  const name = useQuery({
    queryKey: ["report-name", id],
    enabled: folders.isSuccess,
    queryFn: async () => {
      for (const folder of folders.data ?? []) {
        const { reports } = await api.get<Contents>(`/folders/${folder.id}`);
        const found = reports.find((r) => r.id === id);
        if (found) return found.name;
      }
      return "Report";
    },
  });
  const title = name.data ?? "Report";
  useTitle(title);
  return (
    <div className="report-page">
      <h1 className="visually-hidden">{title}</h1>
      <Runner
        key={id}
        name={title}
        promptsKey={["report", id]}
        loadPrompts={(params) => api.post<Prompt[]>(`/reports/${id}/prompts`, { params })}
        begin={(params, format) => api.post<string>(`/reports/${id}/runs`, { params, format })}
        outline={{ path: `/reports/${id}/outline` }}
      />
    </div>
  );
}
