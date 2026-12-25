import { useQuery } from "@tanstack/react-query";
import { api, errorText, problemText, sentence } from "../api";
import { isActive } from "../run/useRun";
import { shortDate } from "../session";
import type { Run } from "../types";
import { Button, Empty, ErrorNote, useTitle } from "../ui";
import { notify } from "../ui/announce";

const STATES: Record<string, [string, string]> = {
  queued: ["Waiting", ""],
  running: ["Running", ""],
  done: ["Done", "on"],
  failed: ["Failed", "bad"],
  cancelled: ["Stopped", ""],
};

export function Runs() {
  useTitle("My runs");
  const runs = useQuery({
    queryKey: ["runs"],
    queryFn: () => api.get<Run[]>("/runs"),
    refetchInterval: (query) => (query.state.data?.some(isActive) ? 1000 : false),
    refetchOnMount: "always",
  });
  const stop = (id: string) =>
    api
      .post(`/runs/${id}/cancel`)
      .then(() => runs.refetch())
      .catch((e: unknown) => notify(errorText(e), true));
  return (
    <main className="page">
      <h1>My runs</h1>
      <ErrorNote error={runs.error} />
      {runs.data?.length === 0 && (
        <Empty title="Nothing here yet">
          <p>Reports you run are kept here for a while, so you can download them again.</p>
        </Empty>
      )}
      {runs.data && runs.data.length > 0 && (
        <div className="table-wrap">
          <table className="list">
            <thead>
              <tr>
                <th scope="col">Report</th>
                <th scope="col">State</th>
                <th scope="col" className="number">
                  Pages
                </th>
                <th scope="col">Started</th>
                <td />
              </tr>
            </thead>
            <tbody>
              {runs.data.map((r) => {
                const [state, tone] = STATES[r.status] ?? [r.status, ""];
                return (
                  <tr key={r.id}>
                    <th scope="row">
                      {r.name}
                      {r.error && <p className="field-error">{sentence(r.error)}</p>}
                      {r.problems.map((p, i) => (
                        <p key={i} className="field-error">
                          {problemText(p)}
                        </p>
                      ))}
                    </th>
                    <td>
                      <span className={`tag ${tone}`}>{state}</span>
                    </td>
                    <td className="number">{r.pages}</td>
                    <td>{shortDate(r.created_at)}</td>
                    <td className="actions">
                      {r.status === "done" && (
                        <a className="button" href={`/api/runs/${r.id}/pdf`} download={`${r.name}.pdf`}>
                          Download PDF
                        </a>
                      )}
                      {isActive(r) && <Button onClick={() => void stop(r.id)}>Stop</Button>}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </main>
  );
}
