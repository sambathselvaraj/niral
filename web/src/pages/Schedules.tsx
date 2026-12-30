import { useQuery } from "@tanstack/react-query";
import { Trash2 } from "lucide-react";
import { useState } from "react";
import { Link } from "react-router";
import { api, errorText } from "../api";
import { FORMATS } from "../run/Export";
import { shortDate, useUser } from "../session";
import type { Schedule } from "../types";
import { Button, ConfirmDialog, Empty, ErrorNote, IconButton, List, ListRow, Tag, useTitle } from "../ui";
import { notify } from "../ui/announce";
import { ScheduleDialog, useMail } from "./ScheduleDialog";
import { describeTiming } from "./timing";

const RESULTS: Record<string, [string, "plain" | "on" | "changed" | "bad"]> = {
  running: ["Sending", "plain"],
  sent: ["Sent", "on"],
  partial: ["Sent to some", "changed"],
  failed: ["Failed", "bad"],
};

export function Schedules() {
  useTitle("Schedules");
  const admin = useUser().role === "admin";
  const mail = useMail();
  const schedules = useQuery({
    queryKey: ["schedules"],
    queryFn: () => api.get<Schedule[]>("/schedules"),
    refetchInterval: (query) => (query.state.data?.some((s) => s.last_status === "running") ? 1000 : 30_000),
    refetchOnMount: "always",
  });
  const [changing, setChanging] = useState<Schedule | null>(null);
  const [deleting, setDeleting] = useState<Schedule | null>(null);
  const act = (work: Promise<unknown>) =>
    void work.then(() => schedules.refetch()).catch((e: unknown) => notify(errorText(e), true));
  const list = schedules.data ?? [];
  return (
    <div className="page">
      <div className="page-head">
        <h1>Schedules</h1>
      </div>
      <ErrorNote error={schedules.error ?? mail.error} />
      {mail.data && !mail.data.available && (
        <Empty title="This server cannot send email yet">
          <p>
            {admin ? (
              <>
                Set up a mail server under <Link to="/admin/email">Email</Link>.
              </>
            ) : (
              "Ask an administrator to set up email."
            )}
          </p>
        </Empty>
      )}
      {mail.data?.available && schedules.isSuccess && list.length === 0 && (
        <Empty title="Nothing is scheduled">
          <p>Open a folder and choose the clock next to a published report to have it sent regularly.</p>
        </Empty>
      )}
      {list.length > 0 && (
        <List heads={["Report", "When", "Last result", "Next"]}>
          {list.map((s) => {
            const [result, tone] = RESULTS[s.last_status ?? ""] ?? ["Not sent yet", "plain"];
            const failing = s.last_status === "failed" || s.last_status === "partial";
            return (
              <ListRow
                key={s.id}
                title={
                  <>
                    {s.report}
                    <p className="hint">
                      {FORMATS[s.format]} to {s.recipients.join(", ")}
                      {!s.mine && `, by ${s.owner}`}
                    </p>
                    {failing &&
                      s.last_error?.split("\n").map((line, i) => (
                        <p key={i} className="field-error">
                          {line}
                        </p>
                      ))}
                  </>
                }
                cells={[
                  describeTiming(s.timing),
                  <>
                    <Tag tone={tone}>{result}</Tag>
                    {s.last_run_at && <p className="hint">{shortDate(s.last_run_at)}</p>}
                  </>,
                  s.enabled ? shortDate(s.next_run_at) : <Tag>Paused</Tag>,
                ]}
                actions={
                  <>
                    {s.mine && mail.data?.available && (
                      <>
                        <Button
                          kind="quiet"
                          label={`Send ${s.report} now`}
                          disabled={s.last_status === "running"}
                          onClick={() => act(api.post(`/schedules/${s.id}/send`))}
                        >
                          Send now
                        </Button>
                        <Button
                          kind="quiet"
                          label={`Change the schedule of ${s.report}`}
                          onClick={() => setChanging(s)}
                        >
                          Change
                        </Button>
                      </>
                    )}
                    {(s.enabled || s.mine) && (
                      <Button
                        kind="quiet"
                        label={`${s.enabled ? "Pause" : "Resume"} the schedule of ${s.report}`}
                        onClick={() => act(api.put(`/schedules/${s.id}/enabled`, !s.enabled))}
                      >
                        {s.enabled ? "Pause" : "Resume"}
                      </Button>
                    )}
                    <IconButton label={`Delete the schedule of ${s.report}`} onClick={() => setDeleting(s)}>
                      <Trash2 size={16} aria-hidden />
                    </IconButton>
                  </>
                }
              />
            );
          })}
        </List>
      )}
      {changing && (
        <ScheduleDialog
          report={{ id: changing.report_id, name: changing.report }}
          schedule={changing}
          onClose={() => setChanging(null)}
        />
      )}
      {deleting && (
        <ConfirmDialog
          title={`Delete the schedule of ${deleting.report}?`}
          action="Delete"
          onClose={() => setDeleting(null)}
          onConfirm={() => api.delete(`/schedules/${deleting.id}`).then(() => schedules.refetch())}
        >
          <p>The report itself stays.</p>
        </ConfirmDialog>
      )}
    </div>
  );
}
