import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { api } from "../api";
import type { Copies, CopyList, JsonValue, Prompt } from "../types";
import { Button, ErrorNote, Field, Select, TextField } from "../ui";
import { notify } from "../ui/announce";

type Picked = Omit<Copies, "address"> & { address?: string };

const NOTHING = "";
const named = (names: readonly string[]) => names.map((name) => [name, name] as const);

/** The list of people that is being chosen. Columns that look right are chosen at first. */
export function usePeople(report: string, on: boolean, prompts: Prompt[] = [], saved: Copies | null) {
  const [picked, setPicked] = useState<Picked>(saved ?? { dataset: "", params: {} });
  const { dataset } = picked;
  const datasets = useQuery({
    queryKey: ["datasets", "schedule", report],
    queryFn: () => api.get<string[]>(`/reports/${report}/datasets`),
    enabled: on,
    gcTime: 0,
  });
  const read = useQuery({
    queryKey: ["columns", "schedule", report, dataset],
    queryFn: ({ signal }) => {
      const copies: Copies = { dataset, address: "", params: {} };
      return api.post<CopyList>(`/reports/${report}/copies`, { copies }, signal);
    },
    enabled: on && dataset !== "",
    gcTime: 0,
    // It reads the rows, so not each time that somebody comes back to the window.
    refetchOnWindowFocus: false,
  });
  const columns = read.data?.columns ?? [];
  const known = (column: string | undefined) => (column && columns.includes(column) ? column : NOTHING);
  // What was saved without a column is meant to have none.
  const guess = dataset !== saved?.dataset;
  const same = (name: string) => columns.find((c) => c.toLowerCase() === name.toLowerCase());
  const column = (name: string) => known(picked.params[name] ?? (guess ? same(name) : undefined));
  const copies: Copies = {
    dataset,
    address: known(picked.address ?? columns.find((c) => /mail/i.test(c))),
    params: Object.fromEntries(prompts.map((p) => [p.name, column(p.name)]).filter(([, c]) => c !== NOTHING)),
  };
  return {
    copies,
    columns,
    datasets: datasets.data ?? [],
    reading: read.isFetching,
    error: datasets.error ?? read.error,
    ready: read.isSuccess,
    choose: (name: string) => setPicked(name === saved?.dataset ? saved : { dataset: name, params: {} }),
    setAddress: (address: string) => setPicked({ ...picked, address }),
    setColumn: (name: string, from: string) =>
      setPicked({ ...picked, params: { ...picked.params, [name]: from } }),
  };
}

interface PeopleProps {
  people: ReturnType<typeof usePeople>;
  prompts: Prompt[];
  domains: string[];
}

/** Where the people are, and which of their columns fill in which values. */
export function PeopleFields({ people, prompts, domains }: PeopleProps) {
  const { copies, columns } = people;
  return (
    <>
      <Field label="List of people" hint="A dataset of the report with a row for each copy.">
        {(ids) => (
          <Select
            {...ids}
            required
            value={copies.dataset}
            options={[["", "Choose…"], ...named(people.datasets)]}
            onChange={people.choose}
          />
        )}
      </Field>
      <p className="hint" role="status">
        {people.reading ? "Reading the list…" : ""}
      </p>
      <ErrorNote error={people.error} />
      {people.ready && (
        <>
          <Field
            label="Email address from"
            hint={domains.length > 0 ? `Only addresses at ${domains.join(", ")}.` : undefined}
          >
            {(ids) => (
              <Select
                {...ids}
                required
                value={copies.address}
                options={[["", "Choose…"], ...named(columns)]}
                onChange={people.setAddress}
              />
            )}
          </Field>
          {prompts.map((p) => (
            <Field key={p.name} label={`${p.label || p.name} from`}>
              {(ids) => (
                <Select
                  {...ids}
                  value={copies.params[p.name] ?? NOTHING}
                  options={[[NOTHING, "The same for everybody"], ...named(columns)]}
                  onChange={(from) => people.setColumn(p.name, from)}
                />
              )}
            </Field>
          ))}
          {Object.keys(copies.params).length === 0 && (
            <p className="hint">
              {prompts.length > 0
                ? "Choose at least one value that comes from the list. It decides what each person sees."
                : "This report has no parameters, so everybody would get the same. Add one that chooses what a person sees."}
            </p>
          )}
        </>
      )}
    </>
  );
}

/** Values as text, by the labels of their parameters. */
export function describeValues(params: Record<string, JsonValue>, prompts: Prompt[] = []) {
  const label = (name: string) => prompts.find((p) => p.name === name)?.label || name;
  return Object.entries(params)
    .map(([name, value]) => `${label(name)}: ${String(value)}`)
    .join(", ");
}

interface CheckProps {
  report: string;
  prompts: Prompt[];
  form: { params: Record<string, JsonValue>; copies: Copies | null };
}

/** Shows who would get what, and sends one of the copies to the person who is looking. */
export function CheckCopies({ report, prompts, form }: CheckProps) {
  // Anything else than what was looked at has to be looked at again.
  const now = JSON.stringify([form.params, form.copies]);
  const [seen, setSeen] = useState<{ key: string; list: CopyList } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [to, setTo] = useState("");
  const [copy, setCopy] = useState("0");
  const list = seen?.key === now ? seen.list : null;
  const complete = form.copies?.address && Object.keys(form.copies.params).length > 0;
  const attempt = async (work: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await work();
    } catch (e) {
      setError(e);
    }
    setBusy(false);
  };
  const look = () =>
    attempt(async () => {
      const { params, copies } = form;
      const list = await api.post<CopyList>(`/reports/${report}/copies`, { params, copies });
      setCopy("0");
      setSeen({ key: now, list });
    });
  const test = () =>
    attempt(async () => {
      await api.post(`/reports/${report}/copies/test`, { ...form, to: to.trim(), copy: Number(copy) });
      notify(`A test was sent to ${to.trim()}.`);
    });
  const count = list?.copies.length ?? 0;
  return (
    <fieldset className="stack tight part">
      <legend>Check it first</legend>
      <p className="hint">Nobody on the list gets anything from this. The list is read again each time it is sent.</p>
      <div className="row">
        <Button onClick={() => void look()} disabled={busy || !complete}>
          Show who gets what
        </Button>
        <span className="hint" role="status">
          {busy ? "One moment…" : list && (count === 1 ? "1 copy" : `${count} copies`)}
        </span>
      </div>
      <ErrorNote error={error} />
      {list && list.problems.length > 0 && (
        <div className="error-note" role="alert">
          {`Nothing can be sent until this is right:\n${list.problems.join("\n")}`}
        </div>
      )}
      {list && count === 0 && list.problems.length === 0 && <p>Nobody is on the list now.</p>}
      {list && count > 0 && (
        <div className="data-grid" role="region" aria-label="Who gets what" tabIndex={0}>
          <table>
            <thead>
              <tr>
                <th scope="col">To</th>
                {Object.keys(form.copies?.params ?? {}).map((name) => (
                  <th key={name} scope="col">
                    {prompts.find((p) => p.name === name)?.label || name}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {list.copies.map((c, i) => (
                <tr key={i}>
                  <th scope="row">{c.address}</th>
                  {Object.keys(form.copies?.params ?? {}).map((name) => (
                    <td key={name}>{String(c.params[name] ?? "")}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      {list && count > 0 && list.problems.length === 0 && (
        <div className="row wrap end">
          <Field label="Try the copy for">
            {(ids) => (
              <Select
                {...ids}
                value={copy}
                options={list.copies.map((c, i) => [String(i), `${c.address} (${describeValues(c.params, prompts)})`])}
                onChange={setCopy}
              />
            )}
          </Field>
          <TextField
            label="Send it to yourself at"
            inputMode="email"
            autoComplete="email"
            autoCorrect="off"
            autoCapitalize="none"
            spellCheck={false}
            value={to}
            onChange={setTo}
            onKeyDown={(e) => {
              if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
              // It would save the schedule.
              e.preventDefault();
              if (!busy && to.trim()) void test();
            }}
          />
          <Button onClick={() => void test()} disabled={busy || !to.trim()}>
            Send a test
          </Button>
        </div>
      )}
    </fieldset>
  );
}
