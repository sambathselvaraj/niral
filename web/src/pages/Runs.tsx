import { useQuery } from "@tanstack/react-query";
import { api, errorText, problemText, sentence } from "../api";
import { FORMATS } from "../run/Export";
import { isActive } from "../run/useRun";
import { shortDate } from "../session";
import type { Run } from "../types";
import { Button, Empty, ErrorNote, List, ListRow, Tag, useTitle } from "../ui";
import { notify } from "../ui/announce";

const STATES: Record<string, [string, "plain" | "on" | "bad"]> = {
  queued: ["Waiting", "plain"],
  running: ["Running", "plain"],
  done: ["Done", "on"],
  failed: ["Failed", "bad"],
  cancelled: ["Stopped", "plain"],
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
    <div className="page">
      <div className="page-head">
        <h1>My runs</h1>
      </div>
      <ErrorNote error={runs.error} />
      {runs.data?.length === 0 && (
        <Empty title="Nothing here yet">
          <p>Reports you run are kept here for a while, so you can download them again.</p>
        </Empty>
      )}
      {runs.data && runs.data.length > 0 && (
        <List heads={["Report", "State", "Pages", "Started"]} numbers={["Pages"]}>
          {runs.data.map((r) => {
            const [state, tone] = STATES[r.status] ?? [r.status, "plain"];
            return (
              <ListRow
                key={r.id}
                title={
                  <>
                    {r.name}
                    {r.error && <p className="field-error">{sentence(r.error)}</p>}
                    {r.problems.map((p, i) => (
                      <p key={i} className="field-error">
                        {problemText(p)}
                      </p>
                    ))}
                  </>
                }
                cells={[<Tag tone={tone}>{state}</Tag>, r.pages, shortDate(r.created_at)]}
                actions={
                  <>
                    {r.status === "done" && (
                      <Button
                        href={`/api/runs/${r.id}/file`}
                        download={`${r.name}.${r.format}`}
                        label={`Download ${FORMATS[r.format]} of ${r.name}`}
                      >
                        {`Download ${FORMATS[r.format]}`}
                      </Button>
                    )}
                    {isActive(r) && <Button onClick={() => void stop(r.id)}>Stop</Button>}
                  </>
                }
              />
            );
          })}
        </List>
      )}
    </div>
  );
}
