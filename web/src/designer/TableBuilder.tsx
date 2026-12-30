import { useQueries, useQuery } from "@tanstack/react-query";
import { Plus, X } from "lucide-react";
import { type ReactNode, useId, useRef, useState } from "react";
import { api } from "../api";
import { ParamInput } from "../run/ParamForm";
import type {
  ColumnRef,
  ConnectionEntry,
  Filter,
  Link,
  Parameter,
  TableDetails,
  TableList,
  TableName,
  TableUse,
} from "../types";
import { Button, Checkbox, DraftInput, ErrorNote, Field, IconButton, Loading, Select } from "../ui";
import { TYPE_OPTIONS } from "./actions";
import * as t from "./tables";

interface Props {
  value: t.TableSource;
  onChange: (value: t.TableSource) => void;
  connections: ConnectionEntry[] | undefined;
  /** Those the report already has. */
  parameters: Parameter[];
}

/** Puts a query together from lists: tables, columns, filters and an order. */
export function TableBuilder({ value, onChange, connections, parameters }: Props) {
  const { connection } = value;
  const list = useQuery({
    queryKey: ["tables", connection],
    enabled: connection !== "",
    queryFn: () => api.get<TableList>(`/connections/${connection}/tables`),
    staleTime: 60_000,
  });
  const used = [...new Map(value.tables.map((table) => [t.tableKey(table), table])).entries()];
  const details = useQueries({
    queries: used.map(([key, { schema, name }]) => ({
      queryKey: ["table", connection, key],
      enabled: connection !== "",
      queryFn: () => {
        const names = new URLSearchParams(schema === null ? { name } : { schema, name });
        return api.get<TableDetails>(`/connections/${connection}/table?${names}`);
      },
      staleTime: 60_000,
    })),
  });
  const known = new Map(used.flatMap(([key], i) => (details[i]?.data ? [[key, details[i].data]] : [])));
  const failed = details.find((d) => d.error)?.error;
  const started = value.tables.length > 0;
  const hidden = connection !== "" && !connections?.some((c) => c.id === connection);
  return (
    <>
      <Field label="Connection">
        {(ids) => (
          <select {...ids} value={connection} onChange={(e) => onChange({ ...value, connection: e.target.value })}>
            <option value="">Choose…</option>
            {connections && hidden && <option value={connection}>One that is not open to you</option>}
            {connections?.map((c) => (
              <option key={c.id} value={c.id}>
                {c.name}
              </option>
            ))}
          </select>
        )}
      </Field>
      {connections && hidden && (
        <p>
          You can change the rest of the report, but not this query. An administrator can open the connection to you.
        </p>
      )}
      {connections?.length === 0 && !hidden && (
        <p>No connection is open to you yet. An administrator can change that under Connections.</p>
      )}
      <ErrorNote error={hidden ? null : (list.error ?? failed)} />
      {(connection || started) && (
        <Tables value={value} onChange={onChange} list={list.data} loading={list.isLoading} known={known} />
      )}
      {started && (
        <>
          <Columns value={value} onChange={onChange} known={known} loading={details.some((d) => d.isLoading)} />
          <Filters value={value} onChange={onChange} known={known} parameters={parameters} />
          <Order value={value} onChange={onChange} known={known} />
        </>
      )}
    </>
  );
}

interface PartProps {
  value: t.TableSource;
  onChange: (value: t.TableSource) => void;
  known: t.Known;
}

function Tables({
  value,
  onChange,
  known,
  list,
  loading,
}: PartProps & { list: TableList | undefined; loading: boolean }) {
  const first = value.tables.length === 0;
  const links = value.tables.flatMap((from) =>
    (known.get(t.tableKey(from))?.links ?? []).map((link) => ({ from: from.id, link })),
  );
  // Not the way back along a link that is already there.
  const isUsed = ({ from, link }: { from: string; link: Link }) => {
    const matches = (table: TableUse | undefined, name: TableName) =>
      table !== undefined && t.tableKey(table) === t.tableKey(name);
    const uses = (id: string) => value.tables.find((x) => x.id === id);
    const joined = (table: TableUse, other: string, forward: boolean) =>
      table.join?.on.length === link.on.length &&
      table.join.on.every(
        (p) =>
          p.to.table === other &&
          link.on.some((l) =>
            forward ? l.column === p.to.column && l.to === p.column : l.column === p.column && l.to === p.to.column,
          ),
      );
    const own = uses(from);
    return (
      value.tables.some((x) => matches(x, link.to) && joined(x, from, true)) ||
      (own?.join?.on.some((p) => matches(uses(p.to.table), link.to) && joined(own, p.to.table, false)) ?? false)
    );
  };
  const offered = links.filter((l) => !isUsed(l));
  return (
    <fieldset className="part stack tight">
      <legend>Tables</legend>
      {value.tables.map((table, i) => (
        <TableCard key={table.id} table={table} first={i === 0} value={value} onChange={onChange} known={known} />
      ))}
      {offered.length > 0 && (
        <div className="stack tight">
          <span id="linked-tables">Add a linked table:</span>
          <div className="row wrap" role="group" aria-labelledby="linked-tables">
            {offered.map(({ from, link }) => (
              <Button
                key={JSON.stringify([from, link])}
                icon={<Plus size={14} aria-hidden />}
                onClick={() => onChange(t.addTable(value, link.to, { from, link }))}
              >
                {`${link.to.name} (${link.on.map((p) => p.column).join(", ")})`}
              </Button>
            ))}
          </div>
        </div>
      )}
      <TablePicker
        label={first ? "Table to start from" : "Any other table"}
        tables={list?.tables}
        loading={loading}
        onPick={(table) => onChange(t.addTable(value, table))}
      />
      {list?.cut_off && <p className="hint">The database has more tables than are listed here.</p>}
    </fieldset>
  );
}

function TablePicker({
  label,
  tables,
  loading,
  onPick,
}: {
  label: string;
  tables: TableName[] | undefined;
  loading: boolean;
  onPick: (table: TableName) => void;
}) {
  const listId = useId();
  const [text, setText] = useState("");
  const [wrong, setWrong] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const add = () => {
    const typed = text.trim().toLowerCase();
    const found =
      tables?.find((x) => t.tableTitle(x) === text.trim()) ??
      tables?.find((x) => t.tableTitle(x).toLowerCase() === typed) ??
      only(tables?.filter((x) => x.name.toLowerCase() === typed));
    if (found) {
      onPick(found);
      setText("");
    } else input.current?.focus();
    setWrong(!found);
  };
  return (
    <div className="row end">
      <div className="grow">
        <Field
          label={label}
          hint={loading ? "Loading the tables…" : "Type a part of the name to find it."}
          error={wrong ? "Choose a table from the list." : undefined}
        >
          {(ids) => (
            <input
              {...ids}
              ref={input}
              list={listId}
              value={text}
              aria-invalid={wrong}
              autoComplete="off"
              autoCorrect="off"
              autoCapitalize="none"
              spellCheck={false}
              onChange={(e) => {
                setText(e.target.value);
                setWrong(false);
              }}
              onKeyDown={(e) => {
                if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
                // Not the dialog's own button.
                e.preventDefault();
                add();
              }}
            />
          )}
        </Field>
        <datalist id={listId}>
          {tables?.map((x) => (
            <option key={t.tableKey(x)} value={t.tableTitle(x)} />
          ))}
        </datalist>
      </div>
      <Button onClick={add} disabled={!text.trim()} icon={<Plus size={14} aria-hidden />}>
        Add table
      </Button>
    </div>
  );
}

const only = <T,>(found: T[] | undefined) => (found?.length === 1 ? found[0] : undefined);

function TableCard({ table, first, value, onChange, known }: PartProps & { table: TableUse; first: boolean }) {
  const title = t.useTitle(value, table.id);
  const needed = t.linkedTo(value, table.id).map((x) => t.useTitle(value, x.id));
  const details = known.get(t.tableKey(table));
  const on = table.join?.on ?? [];
  const at = value.tables.indexOf(table);
  // The first table has to stay the first while others are linked.
  const blocked = first && value.tables.length > 1 ? "the tables below it" : needed.join(", ");
  const setJoin = (changes: Partial<NonNullable<TableUse["join"]>>) => {
    const join = { required: false, on, ...table.join, ...changes };
    onChange({ ...value, tables: value.tables.with(at, { ...table, join }) });
  };
  const earlier = { ...value, tables: value.tables.slice(0, at) };
  return (
    <div className="table-use">
      <div className="row">
        <strong className="grow">{title}</strong>
        <IconButton
          label={blocked ? `To remove ${title}, first remove ${blocked}` : `Remove ${title}`}
          disabled={blocked !== ""}
          onClick={() => onChange(t.removeTable(value, table.id))}
        >
          <X size={14} aria-hidden />
        </IconButton>
      </div>
      {!first && (
        <>
          {(on.length ? on : [null]).map((pair, i) => (
            <div key={i} className="row wrap filter">
              <span>{i ? "and" : "where"}</span>
              <ColumnSelect
                label={`Column of ${title}`}
                query={{ ...value, tables: [table] }}
                known={known}
                value={pair && { table: table.id, column: pair.column }}
                onChange={({ column }) => {
                  const to = pair?.to ?? { table: "", column: "" };
                  setJoin({ on: on.toSpliced(i, 1, { column, to }) });
                }}
              />
              <span>equals</span>
              <ColumnSelect
                label={`Column that ${title} is linked to`}
                query={earlier}
                known={known}
                value={pair && pair.to.table ? pair.to : null}
                onChange={(to) => setJoin({ on: on.toSpliced(i, 1, { column: pair?.column ?? "", to }) })}
              />
              {on.length > 1 && (
                <IconButton
                  label={`Remove part ${i + 1} of the link`}
                  onClick={() => setJoin({ on: on.toSpliced(i, 1) })}
                >
                  <X size={14} aria-hidden />
                </IconButton>
              )}
            </div>
          ))}
          <div className="row wrap">
            <Checkbox
              label={`Leave out rows that have no match in ${title}`}
              checked={table.join?.required ?? false}
              onChange={(required) => setJoin({ required })}
            />
            {on.length > 0 && (
              <Button
                onClick={() => setJoin({ on: [...on, { column: "", to: { table: "", column: "" } }] })}
                icon={<Plus size={14} aria-hidden />}
              >
                Another pair of columns
              </Button>
            )}
          </div>
          {t.mayRepeat(details, on) && (
            <p className="hint">
              Several rows of {title} can match. The rows above it are then repeated, so their amounts would be added up
              more than once.
            </p>
          )}
        </>
      )}
    </div>
  );
}

/** A column of any table in the query. One that is gone from the database stays visible. */
function ColumnSelect({
  label,
  query,
  known,
  value,
  chosenOnly,
  onChange,
}: {
  label: string;
  query: t.TableSource;
  known: t.Known;
  value: ColumnRef | null;
  chosenOnly?: boolean;
  onChange: (ref: ColumnRef) => void;
}) {
  const chosen = value?.column ? t.refKey(value) : "";
  const groups = query.tables.map((table) => ({
    table,
    columns: (known.get(t.tableKey(table))?.columns ?? [])
      .filter((c) => c.type !== null)
      .map((c) => ({ key: t.refKey({ table: table.id, column: c.name }), name: c.name }))
      .filter((c) => !chosenOnly || query.columns.some((p) => t.refKey(p) === c.key)),
  }));
  const isListed = groups.some((g) => g.columns.some((c) => c.key === chosen));
  return (
    <select aria-label={label} value={chosen} required onChange={(e) => onChange(t.refOf(e.target.value))}>
      <option value="" disabled>
        Choose a column…
      </option>
      {chosen && !isListed && <option value={chosen}>{value?.column}</option>}
      {groups.map((g) => (
        <optgroup key={g.table.id} label={t.useTitle(query, g.table.id)}>
          {g.columns.map((c) => (
            <option key={c.key} value={c.key}>
              {c.name}
            </option>
          ))}
        </optgroup>
      ))}
    </select>
  );
}

const TYPE_NAMES = new Map<string, string>(TYPE_OPTIONS);

function Columns({ value, onChange, known, loading }: PartProps & { loading: boolean }) {
  return (
    <fieldset className="part stack tight">
      <legend>Columns</legend>
      {loading && <Loading>Loading the columns…</Loading>}
      {value.tables.map((table) => {
        const title = t.useTitle(value, table.id);
        const details = known.get(t.tableKey(table));
        const usable = details?.columns.filter((c) => c.type !== null).map((c) => c.name) ?? [];
        const picked = value.columns.filter((c) => c.table === table.id);
        const gone = details ? picked.filter((c) => !details.columns.some((d) => d.name === c.column)) : [];
        const toggle = (names: string[], on: boolean) => onChange(t.pickColumns(value, table.id, names, on));
        const all = usable.length > 0 && usable.every((name) => picked.some((c) => c.column === name));
        if (!details) {
          return (
            picked.length > 0 && (
              <p key={table.id}>
                {title}: {picked.map((c) => c.column).join(", ")}
              </p>
            )
          );
        }
        return (
          <fieldset key={table.id}>
            <legend>{title}</legend>
            <div className="column-list">
              {details.columns.map((c) => {
                const name = picked.find((p) => p.column === c.name)?.name;
                const type = c.type ? (TYPE_NAMES.get(c.type) ?? "") : `${c.stored_as}, cannot be used`;
                return (
                  <Checkbox
                    key={c.name}
                    label={c.name}
                    detail={name && name !== c.name ? `${type}, called ${name}` : type}
                    checked={name !== undefined}
                    disabled={c.type === null}
                    onChange={(on) => toggle([c.name], on)}
                  />
                );
              })}
              {gone.map((c) => (
                <Checkbox
                  key={c.column}
                  label={c.column}
                  detail="No longer in the database"
                  checked
                  onChange={() => toggle([c.column], false)}
                />
              ))}
            </div>
            <Button onClick={() => toggle(usable, !all)} label={`${all ? "Clear" : "Choose"} all columns of ${title}`}>
              {all ? "Clear all" : "Choose all"}
            </Button>
          </fieldset>
        );
      })}
    </fieldset>
  );
}

function Filters({ value, onChange, known, parameters }: PartProps & { parameters: Parameter[] }) {
  const { filters } = value;
  const set = (i: number, filter: Filter) => onChange({ ...value, filters: filters.with(i, filter) });
  const names = [...new Set([...parameters, ...t.parametersOf(value)].map((p) => p.name))];
  const start = firstColumn(value, known);
  return (
    <fieldset className="part stack tight">
      <legend>Filters</legend>
      {filters.length > 1 && (
        <Field label="Show rows that match">
          {(ids) => (
            <Select
              {...ids}
              value={value.any ? "any" : "all"}
              options={[
                ["all", "All of these filters"],
                ["any", "At least one of these filters"],
              ]}
              onChange={(any) => onChange({ ...value, any: any === "any" })}
            />
          )}
        </Field>
      )}
      {filters.map((filter, i) => (
        <FilterRow
          key={i}
          number={i + 1}
          query={value}
          known={known}
          filter={filter}
          names={names}
          isKnown={(name) => parameters.some((p) => p.name === name)}
          onChange={(f) => set(i, f)}
          onRemove={() => onChange({ ...value, filters: filters.toSpliced(i, 1) })}
        />
      ))}
      <div>
        <Button
          disabled={!start}
          icon={<Plus size={14} aria-hidden />}
          onClick={() =>
            start && onChange({ ...value, filters: [...filters, t.newFilter(start, t.columnAt(value, known, start))] })
          }
        >
          Add a filter
        </Button>
      </div>
    </fieldset>
  );
}

function firstColumn(query: t.TableSource, known: t.Known): ColumnRef | undefined {
  const [table] = query.tables;
  const column = table && known.get(t.tableKey(table))?.columns.find((c) => c.type !== null);
  return column && { table: table.id, column: column.name };
}

const FIXED = "";
const NEW = " new";

function FilterRow({
  number,
  query,
  known,
  filter,
  names,
  isKnown,
  onChange,
  onRemove,
}: {
  number: number;
  query: t.TableSource;
  known: t.Known;
  filter: Filter;
  names: string[];
  isKnown: (name: string) => boolean;
  onChange: (filter: Filter) => void;
  onRemove: () => void;
}) {
  const operand = filter.value;
  const parameter = operand && "parameter" in operand ? operand.parameter : null;
  const list = t.takesList(filter.test);
  const clean = (name: string) => t.parameterName(name, []);
  let value: ReactNode = null;
  if (operand && parameter === null) {
    value = (
      <ParamInput
        prompt={{
          name: "",
          label: "Value",
          type: t.askFor(filter.type),
          multi: list,
          required: true,
          default: null,
          options: null,
        }}
        value={"fixed" in operand ? operand.fixed : null}
        onChange={(fixed) => onChange({ ...filter, value: { fixed } })}
      />
    );
  } else if (parameter !== null && !isKnown(parameter)) {
    value = (
      <Field label="Name of the parameter" hint="It is added to the report.">
        {(ids) => (
          <DraftInput
            {...ids}
            value={parameter}
            spellCheck={false}
            onCommit={(name) => onChange({ ...filter, value: { parameter: clean(name) } })}
          />
        )}
      </Field>
    );
  }
  return (
    <fieldset className="table-use">
      <legend className="visually-hidden">Filter {number}</legend>
      <div className="row wrap filter">
        <ColumnSelect
          label="Column"
          query={query}
          known={known}
          value={filter}
          onChange={(ref) => {
            const next = t.newFilter(ref, t.columnAt(query, known, ref));
            // The same kind of column can go on with the same test and value.
            onChange(next.type === filter.type ? { ...filter, ...ref, zoned: next.zoned } : next);
          }}
        />
        <Select
          aria-label="Test"
          value={filter.test}
          options={t.TESTS[filter.type]}
          onChange={(test) => onChange(t.setTest(filter, test))}
        />
        {operand && (
          <Select
            aria-label="What it is compared with"
            value={parameter ?? FIXED}
            options={[
              [FIXED, list ? "these values" : "this value"],
              ...names.map((n) => [n, `the parameter ${n}`] as const),
              [NEW, "a new parameter"],
            ]}
            onChange={(choice) => {
              if (choice === FIXED) onChange({ ...filter, value: { fixed: null }, optional: false });
              else {
                const name = choice === NEW ? t.parameterName(filter.column, names) : choice;
                onChange({ ...filter, value: { parameter: name } });
              }
            }}
          />
        )}
        <span className="grow" />
        <IconButton label={`Remove filter ${number}`} onClick={onRemove}>
          <X size={14} aria-hidden />
        </IconButton>
      </div>
      {value}
      {parameter !== null && (
        <Checkbox
          label="Leave this filter out when no value is given"
          checked={filter.optional}
          onChange={(optional) => onChange({ ...filter, optional })}
        />
      )}
    </fieldset>
  );
}

function Order({ value, onChange, known }: PartProps) {
  const { sort } = value;
  const isSorted = (c: ColumnRef) => sort.some((s) => t.refKey(s) === t.refKey(c));
  const start = value.columns.find((c) => !isSorted(c));
  return (
    <fieldset className="part stack tight">
      <legend>Order</legend>
      {sort.map((s, i) => (
        <div key={i} className="row wrap filter">
          <span>{i ? "then by" : "by"}</span>
          <ColumnSelect
            label={`Column ${i + 1} to sort by`}
            query={value}
            known={known}
            value={s}
            chosenOnly={value.distinct}
            onChange={(ref) => onChange({ ...value, sort: sort.with(i, { ...ref, descending: s.descending }) })}
          />
          <Select
            aria-label={`Direction ${i + 1}`}
            value={s.descending ? "down" : "up"}
            options={[
              ["up", "smallest or A first"],
              ["down", "largest or Z first"],
            ]}
            onChange={(to) => onChange({ ...value, sort: sort.with(i, { ...s, descending: to === "down" }) })}
          />
          <IconButton
            label={`Do not sort by ${s.column}`}
            onClick={() => onChange({ ...value, sort: sort.toSpliced(i, 1) })}
          >
            <X size={14} aria-hidden />
          </IconButton>
        </div>
      ))}
      <div>
        <Button
          disabled={!start}
          icon={<Plus size={14} aria-hidden />}
          onClick={() =>
            start &&
            onChange({ ...value, sort: [...sort, { table: start.table, column: start.column, descending: false }] })
          }
        >
          Sort by a column
        </Button>
      </div>
      <Checkbox
        label="Leave out repeated rows"
        detail="For a list of choices, for example"
        checked={value.distinct}
        onChange={(distinct) => onChange(t.setDistinct(value, distinct))}
      />
    </fieldset>
  );
}
