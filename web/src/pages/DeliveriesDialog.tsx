import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { api, errorText, sentence } from "../api";
import { shortDate } from "../session";
import type { Delivery, Schedule } from "../types";
import { Button, Dialog, ErrorNote, List, ListRow, Tag } from "../ui";
import { notify } from "../ui/announce";
import { describeValues } from "./copies";
import { useMail } from "./ScheduleDialog";

const STATES: Record<Delivery["status"], [string, "plain" | "on" | "changed" | "bad"]> = {
  waiting: ["Waiting", "plain"],
  sending: ["Sending", "plain"],
  sent: ["Sent", "on"],
  failed: ["Not sent", "bad"],
  unknown: ["Not certain", "changed"],
};

/** What needs somebody comes first. */
const ORDER: Delivery["status"][] = ["failed", "unknown", "sending", "waiting", "sent"];

interface Props {
  schedule: Schedule;
  onChange: () => void;
  onClose: () => void;
}

/** Who got their copy the last time, with another try for those who did not. */
export function DeliveriesDialog({ schedule, onChange, onClose }: Props) {
  const mail = useMail();
  const running = schedule.last_status === "running";
  const log = useQuery({
    queryKey: ["deliveries", schedule.id, schedule.last_status],
    queryFn: () => api.get<Delivery[]>(`/schedules/${schedule.id}/deliveries`),
    refetchInterval: running ? 1000 : false,
    refetchOnMount: "always",
    placeholderData: (before) => before,
  });
  const [busy, setBusy] = useState(false);
  const act = async (work: Promise<unknown>) => {
    setBusy(true);
    try {
      await work;
      await log.refetch();
      onChange();
    } catch (e) {
      notify(errorText(e), true);
    }
    setBusy(false);
  };
  const retry = (only: string | null) => void act(api.post(`/schedules/${schedule.id}/retry`, only));
  const all = log.data ?? [];
  const failed = all.filter((d) => d.status === "failed").length;
  const waiting = all.some((d) => d.status === "waiting");
  const may = schedule.mine && mail.data?.available && !running;
  const sorted = all.toSorted((a, b) => ORDER.indexOf(a.status) - ORDER.indexOf(b.status));
  return (
    <Dialog
      title={`Who got ${schedule.report}`}
      size="large"
      onClose={onClose}
      footer={
        <>
          {running && waiting && (
            <Button
              kind="danger"
              disabled={busy}
              onClick={() => void act(api.post(`/schedules/${schedule.id}/stop`))}
            >
              Stop sending
            </Button>
          )}
          {may && failed > 0 && (
            <Button disabled={busy} onClick={() => retry(null)}>
              {`Send the ${failed} that failed again`}
            </Button>
          )}
          <Button kind="primary" onClick={onClose}>
            Close
          </Button>
        </>
      }
    >
      <ErrorNote error={log.error} />
      <p className="hint">
        This is about the last time only. Anybody shown as sent was accepted by the mail server, and can still have it
        in their spam folder.
      </p>
      {all.length > 0 && (
        <List heads={["To", "Values", "State"]}>
          {sorted.map((d) => {
            const [state, tone] = STATES[d.status];
            return (
              <ListRow
                key={d.id}
                title={
                  <>
                    {d.address}
                    {d.error && <p className="field-error">{sentence(d.error)}</p>}
                  </>
                }
                cells={[
                  describeValues(d.params),
                  <>
                    <Tag tone={tone}>{state}</Tag>
                    {d.finished_at && <p className="hint">{shortDate(d.finished_at)}</p>}
                  </>,
                ]}
                actions={
                  may && (d.status === "failed" || d.status === "unknown") ? (
                    <Button
                      kind="quiet"
                      label={`Send the copy for ${d.address} again`}
                      disabled={busy}
                      onClick={() => retry(d.id)}
                    >
                      Send again
                    </Button>
                  ) : null
                }
              />
            );
          })}
        </List>
      )}
    </Dialog>
  );
}
