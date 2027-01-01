import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useId, useRef, useState } from "react";
import { api } from "../api";
import { FORMATS } from "../run/Export";
import { cleaned, ParamInput, stillFitting, useDependent, type Values, waitsFor } from "../run/ParamForm";
import type { MailInfo, On, OutputFormat, Prompt, Schedule } from "../types";
import { Button, Checkbox, Dialog, ErrorNote, Field, Select, TextField } from "../ui";
import { notify } from "../ui/announce";
import { CheckCopies, PeopleFields, usePeople } from "./copies";
import { WEEKDAYS } from "./timing";

const EVERY = [
  ["day", "Every day"],
  ["week", "On some weekdays"],
  ["month", "Once a month"],
] as const;

const WHO = [
  ["same", "The same file for everybody"],
  ["own", "A copy of their own for each person on a list"],
] as const;

const FILES = Object.entries(FORMATS) as [OutputFormat, string][];

export function useMail() {
  return useQuery({ queryKey: ["mail"], queryFn: () => api.get<MailInfo>("/mail") });
}

const NO_PROMPTS: Prompt[] = [];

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
  const [entered, setChosen] = useState<Values>((schedule?.params as Values | undefined) ?? {});
  const load = (params: Values) => {
    const path = `/reports/${report.id}/prompts`;
    return Object.keys(params).length > 0 ? api.post<Prompt[]>(path, { params }) : api.get<Prompt[]>(path);
  };
  const first = useQuery({
    queryKey: ["prompts", "schedule", report.id],
    queryFn: () => load(entered),
    gcTime: 0,
  });
  const asked = useDependent(first.data ?? NO_PROMPTS, load);
  const { prompts } = asked;
  const chosen = stillFitting(prompts, entered);
  const [on, setOn] = useState<On>(schedule?.timing.on ?? { every: "week", days: [1] });
  const [time, setTime] = useState(schedule?.timing.time ?? "07:00");
  const [zone, setZone] = useState(schedule?.timing.time_zone ?? Intl.DateTimeFormat().resolvedOptions().timeZone);
  const [format, setFormat] = useState<OutputFormat>(schedule?.format ?? "pdf");
  const [who, setWho] = useState<(typeof WHO)[number][0]>(schedule?.copies ? "own" : "same");
  const people = usePeople(report.id, who === "own", prompts, schedule?.copies ?? null);
  const [recipients, setRecipients] = useState(schedule?.recipients.join("\n") ?? "");
  const [subject, setSubject] = useState(schedule?.subject ?? "");
  const [message, setMessage] = useState(schedule?.message ?? "");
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

  const own = who === "own";
  const listed = own ? people.copies.params : {};
  const form = {
    timing: { on, time: time.slice(0, 5), time_zone: zone.trim() },
    params: cleaned(Object.fromEntries(Object.entries(chosen).filter(([name]) => !(name in listed)))),
    format,
    recipients: own ? [] : recipients.split(/[\n,;]+/).filter((r) => r.trim()),
    copies: own ? people.copies : null,
    subject: subject.trim(),
    message: message.trim(),
  };
  const save = async () => {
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
  const values = prompts.filter((p) => !(p.name in listed));
  return (
    <Dialog
      title={`${schedule ? "Change the schedule of" : "Schedule"} ${report.name}`}
      onClose={onClose}
      dirty={touched}
      onSubmit={() => void save()}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" kind="primary" disabled={saving || !first.isSuccess || (own && !people.ready)}>
            {saving ? "Saving…" : "Save schedule"}
          </Button>
        </>
      }
    >
      <div className="stack" onChange={change}>
        <div ref={summary} tabIndex={-1}>
          <ErrorNote error={error ?? first.error ?? asked.error ?? mail.error} />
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
        <fieldset className="stack tight part">
          <legend>Who gets it</legend>
          <Field label="What they get">
            {(ids) => <Select {...ids} value={who} options={WHO} onChange={setWho} />}
          </Field>
          {own ? (
            <PeopleFields people={people} prompts={prompts} domains={domains} />
          ) : (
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
          )}
        </fieldset>
        {values.length > 0 && (
          <fieldset className="stack tight part">
            <legend>{own ? "The same values for everybody" : "Values"}</legend>
            {values.map((p) => {
              const set = p.name in chosen;
              return (
                <div key={p.name}>
                  <ParamInput
                    // A value of its own is what counts. The report can work out all others.
                    prompt={{ ...p, required: p.required && p.default === null }}
                    hint={waitsFor(p, prompts)}
                    value={chosen[p.name] ?? p.default}
                    onChange={(value) => {
                      change();
                      const others = without(chosen, p.name);
                      const same = JSON.stringify(value) === JSON.stringify(p.default);
                      const next = same ? others : { ...others, [p.name]: value };
                      setChosen(next);
                      asked.entered(p.name, next);
                    }}
                  />
                  <p className="hint">
                    {p.hidden && "Hidden from people who run the report. "}
                    {set ? "Always this value. " : "Follows the report, which works it out again for each run."}
                    {set && (
                      <Button
                        kind="quiet"
                        label={`Let the report choose ${p.label || p.name}`}
                        onClick={() => {
                          change();
                          const others = without(chosen, p.name);
                          setChosen(others);
                          asked.entered(p.name, others);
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
        {own && people.ready && <CheckCopies report={report.id} prompts={prompts} form={form} />}
      </div>
    </Dialog>
  );
}
