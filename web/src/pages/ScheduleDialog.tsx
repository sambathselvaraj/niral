import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useId, useRef, useState } from "react";
import { api } from "../api";
import { FORMATS } from "../run/Export";
import { cleaned, ParamInput, type Values } from "../run/ParamForm";
import type { MailInfo, On, OutputFormat, Prompt, Schedule } from "../types";
import { Button, Checkbox, Dialog, ErrorNote, Field, Select, TextField } from "../ui";
import { notify } from "../ui/announce";
import { WEEKDAYS } from "./timing";

const EVERY = [
  ["day", "Every day"],
  ["week", "On some weekdays"],
  ["month", "Once a month"],
] as const;

const FILES = Object.entries(FORMATS) as [OutputFormat, string][];

export function useMail() {
  return useQuery({ queryKey: ["mail"], queryFn: () => api.get<MailInfo>("/mail"), staleTime: Infinity });
}

const without = (values: Values, name: string): Values =>
  Object.fromEntries(Object.entries(values).filter(([key]) => key !== name));

interface Props {
  report: { id: string; name: string };
  /** The schedule to change, or nothing for a new one. */
  schedule?: Schedule;
  onClose: () => void;
}

/** Plans when a report is sent, to whom and with which values. */
export function ScheduleDialog({ report, schedule, onClose }: Props) {
  const queries = useQueryClient();
  const mail = useMail();
  const prompts = useQuery({
    queryKey: ["prompts", "schedule", report.id],
    queryFn: () => api.get<Prompt[]>(`/reports/${report.id}/prompts`),
    gcTime: 0,
  });
  const [on, setOn] = useState<On>(schedule?.timing.on ?? { every: "week", days: [1] });
  const [time, setTime] = useState(schedule?.timing.time ?? "07:00");
  const [zone, setZone] = useState(schedule?.timing.time_zone ?? Intl.DateTimeFormat().resolvedOptions().timeZone);
  const [format, setFormat] = useState<OutputFormat>(schedule?.format ?? "pdf");
  const [recipients, setRecipients] = useState(schedule?.recipients.join("\n") ?? "");
  const [subject, setSubject] = useState(schedule?.subject ?? "");
  const [message, setMessage] = useState(schedule?.message ?? "");
  const [chosen, setChosen] = useState<Values>((schedule?.params as Values | undefined) ?? {});
  const [touched, setTouched] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<unknown>(null);
  // Whatever was wrong may be right after a change.
  const change = () => {
    setTouched(true);
    setError(null);
  };
  const summary = useRef<HTMLDivElement>(null);
  const zones = useId();

  const save = async () => {
    const form = {
      timing: { on, time: time.slice(0, 5), time_zone: zone.trim() },
      params: cleaned(chosen),
      format,
      recipients: recipients.split(/[\n,;]+/).filter((r) => r.trim()),
      subject: subject.trim(),
      message: message.trim(),
    };
    setSaving(true);
    try {
      if (schedule) await api.put(`/schedules/${schedule.id}`, form);
      else await api.post(`/reports/${report.id}/schedules`, form);
      void queries.invalidateQueries({ queryKey: ["schedules"] });
      notify(`The schedule for ${report.name} was saved.`);
      onClose();
    } catch (e) {
      setError(e);
      setSaving(false);
      summary.current?.focus();
    }
  };
  const domains = mail.data?.domains ?? [];
  return (
    <Dialog
      title={`${schedule ? "Change the schedule of" : "Schedule"} ${report.name}`}
      onClose={onClose}
      dirty={touched}
      onSubmit={() => void save()}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" kind="primary" disabled={saving || !prompts.isSuccess}>
            {saving ? "Saving…" : "Save schedule"}
          </Button>
        </>
      }
    >
      <div className="stack" onChange={change}>
        <div ref={summary} tabIndex={-1}>
          <ErrorNote error={error ?? prompts.error ?? mail.error} />
        </div>
        <fieldset className="stack tight part">
          <legend>When</legend>
          <div className="row wrap end">
            <Field label="Repeat">
              {(ids) => (
                <Select
                  {...ids}
                  value={on.every}
                  options={EVERY}
                  onChange={(every) =>
                    setOn(
                      every === "week"
                        ? { every, days: [1] }
                        : every === "month"
                          ? { every, day: 1 }
                          : { every: "day" },
                    )
                  }
                />
              )}
            </Field>
            {on.every === "month" && (
              <TextField
                label="Day"
                type="number"
                min={1}
                max={31}
                required
                value={on.day ? String(on.day) : ""}
                onChange={(day) => setOn({ every: "month", day: Number(day) })}
              />
            )}
            <TextField label="Time" type="time" required value={time} onChange={setTime} />
            <TextField label="Time zone" list={zones} required value={zone} onChange={setZone} />
            <datalist id={zones}>
              {Intl.supportedValuesOf("timeZone").map((z) => (
                <option key={z} value={z} />
              ))}
            </datalist>
          </div>
          {on.every === "month" && on.day > 28 && <p className="hint">Shorter months use their last day instead.</p>}
          {on.every === "week" && (
            <div className="weekdays" role="group" aria-label="Weekdays">
              {WEEKDAYS.map((name, i) => (
                <Checkbox
                  key={name}
                  label={name}
                  checked={on.days.includes(i + 1)}
                  onChange={(yes) => {
                    change();
                    const days = on.days.filter((d) => d !== i + 1);
                    setOn({ every: "week", days: yes ? [...days, i + 1].sort() : days });
                  }}
                />
              ))}
            </div>
          )}
        </fieldset>
        {prompts.data && prompts.data.length > 0 && (
          <fieldset className="stack tight part">
            <legend>Values</legend>
            {prompts.data.map((p) => {
              const set = p.name in chosen;
              return (
                <div key={p.name}>
                  <ParamInput
                    // A value of its own is what counts. The report can work out all others.
                    prompt={{ ...p, required: p.required && p.default === null }}
                    value={chosen[p.name] ?? p.default}
                    onChange={(value) => {
                      change();
                      const others = without(chosen, p.name);
                      const same = JSON.stringify(value) === JSON.stringify(p.default);
                      setChosen(same ? others : { ...others, [p.name]: value });
                    }}
                  />
                  <p className="hint">
                    {set ? "Always this value. " : "Follows the report, which works it out again for each run."}
                    {set && (
                      <Button
                        kind="quiet"
                        label={`Let the report choose ${p.label || p.name}`}
                        onClick={() => {
                          change();
                          const others = without(chosen, p.name);
                          setChosen(others);
                        }}
                      >
                        Let the report choose
                      </Button>
                    )}
                  </p>
                </div>
              );
            })}
          </fieldset>
        )}
        <fieldset className="stack tight part">
          <legend>Email</legend>
          <Field
            label="Send to"
            hint={`One address per line, up to 20.${domains.length > 0 ? ` Only ${domains.join(", ")}.` : ""}`}
          >
            {(ids) => (
              <textarea
                {...ids}
                rows={3}
                required
                autoCorrect="off"
                autoCapitalize="none"
                spellCheck={false}
                value={recipients}
                onChange={(e) => setRecipients(e.target.value)}
              />
            )}
          </Field>
          <Field label="Attach as">
            {(ids) => <Select {...ids} value={format} options={FILES} onChange={setFormat} />}
          </Field>
          <TextField
            label="Subject"
            hint="Leave it empty to use the name of the report."
            maxLength={200}
            value={subject}
            onChange={setSubject}
          />
          <Field label="Message">
            {(ids) => (
              <textarea
                {...ids}
                rows={3}
                maxLength={5000}
                value={message}
                onChange={(e) => setMessage(e.target.value)}
              />
            )}
          </Field>
        </fieldset>
      </div>
    </Dialog>
  );
}
