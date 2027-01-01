import { useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { api, setSignedOutHandler } from "../api";
import { Runner } from "../run/Runner";
import type { Embedded, Prompt } from "../types";
import { Empty, ErrorNote, LoadingPage } from "../ui";

/** One report for a visitor of another website. */
export function Embed() {
  const [ended, setEnded] = useState(false);
  useEffect(() => {
    setSignedOutHandler(() => setEnded(true));
    return () => setSignedOutHandler(() => {});
  }, []);
  const report = useQuery({
    queryKey: ["embedded"],
    staleTime: Infinity,
    queryFn: ({ signal }) => api.get<Embedded>("", signal),
  });
  const name = report.data?.name;
  useEffect(() => {
    if (name) document.title = name;
  }, [name]);

  if (ended) {
    return (
      <main>
        <Empty title="This report has been open for too long">
          <p>Load the page again to see it.</p>
        </Empty>
      </main>
    );
  }
  if (report.isPending) return <LoadingPage />;
  if (report.error) {
    return (
      <main className="page">
        <ErrorNote error={report.error} />
      </main>
    );
  }
  const { prompts } = report.data;
  return (
    <main className="embedded">
      <h1 className="visually-hidden">{report.data.name}</h1>
      <Runner
        name={report.data.name}
        promptsKey={["embedded"]}
        loadPrompts={(params) =>
          Object.keys(params).length > 0 ? api.post<Prompt[]>("/prompts", { params }) : Promise.resolve(prompts)
        }
        begin={(params, format) => api.post<string>("/runs", { params, format })}
      />
    </main>
  );
}
