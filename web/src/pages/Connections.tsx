import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Pencil, Plug, Plus, Trash2, Users } from "lucide-react";
import { useState } from "react";
import { api, errorText } from "../api";
import { ContentPicker } from "../designer/ContentPicker";
import type {
  ConnectionEntry,
  ConnectionGrants,
  ConnectionSettings,
  ServerSettings,
  User,
  UserGroup,
} from "../types";
import {
  Button,
  Checkbox,
  ConfirmDialog,
  Dialog,
  Empty,
  ErrorNote,
  Field,
  IconButton,
  List,
  ListRow,
  Select,
  TextField,
  useTitle,
} from "../ui";
import { notify } from "../ui/announce";

type Kind = ConnectionSettings["type"];

const KINDS = [
  ["postgres", "PostgreSQL"],
  ["mysql", "MySQL or MariaDB"],
  ["sqlserver", "SQL Server"],
  ["sqlite_file", "SQLite, uploaded file"],
  ["sqlite", "SQLite, file on the server"],
] as const satisfies readonly (readonly [Kind, string])[];

const PORTS = { postgres: 5432, mysql: 3306, sqlserver: 1433 };

function blank(kind: Kind): ConnectionSettings {
  if (kind === "sqlite") return { type: kind, path: "" };
  if (kind === "sqlite_file") return { type: kind, file: "" };
  return { type: kind, host: "", port: PORTS[kind], database: "", user: "", tls: "prefer" };
}

type Asking = { what: "edit" | "grants" | "delete"; entry: ConnectionEntry } | { what: "new" };

export function Connections() {
  useTitle("Connections");
  const queries = useQueryClient();
  const [asking, setAsking] = useState<Asking | null>(null);
  const [testing, setTesting] = useState("");
  const list = useQuery({
    queryKey: ["connections"],
    queryFn: () => api.get<ConnectionEntry[]>("/connections"),
  });
  const close = () => {
    setAsking(null);
    void queries.invalidateQueries({ queryKey: ["connections"] });
  };
  const test = async (c: ConnectionEntry) => {
    setTesting(c.id);
    try {
      await api.post(`/connections/${c.id}/test`);
      notify(`${c.name} works.`);
    } catch (e) {
      notify(`${c.name}: ${errorText(e)}`, true);
    } finally {
      setTesting("");
    }
  };
  return (
    <div className="page">
      <div className="page-head">
        <h1>Connections</h1>
        <Button kind="primary" onClick={() => setAsking({ what: "new" })} icon={<Plus size={14} aria-hidden />}>
          Add a connection
        </Button>
      </div>
      <p className="muted">
        Databases that reports can read. Give each one a database account that can only read, because that is what
        really protects the data.
      </p>
      <ErrorNote error={list.error} />
      {list.data?.length === 0 && <Empty title="No connections yet" />}
      {list.data && list.data.length > 0 && (
        <List heads={["Name", "Kind", "Where"]}>
          {list.data.map((c) => (
            <ListRow
              key={c.id}
              title={c.name}
              cells={[KINDS.find(([k]) => k === c.kind)?.[1], where(c.settings)]}
              actions={
                <>
                  <Button
                    kind="quiet"
                    disabled={testing === c.id}
                    onClick={() => void test(c)}
                    icon={<Plug size={14} aria-hidden />}
                  >
                    {testing === c.id ? "Testing…" : "Test"}
                  </Button>
                  <IconButton label={`Who can use ${c.name}`} onClick={() => setAsking({ what: "grants", entry: c })}>
                    <Users size={16} aria-hidden />
                  </IconButton>
                  <IconButton label={`Edit ${c.name}`} onClick={() => setAsking({ what: "edit", entry: c })}>
                    <Pencil size={16} aria-hidden />
                  </IconButton>
                  <IconButton label={`Delete ${c.name}`} onClick={() => setAsking({ what: "delete", entry: c })}>
                    <Trash2 size={16} aria-hidden />
                  </IconButton>
                </>
              }
            />
          ))}
        </List>
      )}
      {asking?.what === "new" && <ConnectionDialog entry={null} onClose={close} />}
      {asking?.what === "edit" && <ConnectionDialog entry={asking.entry} onClose={close} />}
      {asking?.what === "grants" && <GrantsDialog entry={asking.entry} onClose={close} />}
      {asking?.what === "delete" && (
        <ConfirmDialog
          title={`Delete ${asking.entry.name}?`}
          action="Delete"
          onClose={close}
          onConfirm={() => api.delete(`/connections/${asking.entry.id}`)}
        >
          <p>Its password is deleted too. This cannot be undone.</p>
        </ConfirmDialog>
      )}
    </div>
  );
}

function where(settings: ConnectionSettings | null) {
  if (!settings) return "";
  if ("host" in settings) return `${settings.host}:${settings.port}/${settings.database}`;
  return "path" in settings ? settings.path : "";
}

function ConnectionDialog({ entry, onClose }: { entry: ConnectionEntry | null; onClose: () => void }) {
  const [name, setName] = useState(entry?.name ?? "");
  const [settings, setSettings] = useState(entry?.settings ?? blank("postgres"));
  const [password, setPassword] = useState("");
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const save = async () => {
    setBusy(true);
    setError(null);
    const withPassword = "host" in settings && (password !== "" || !entry);
    const body = { name: name.trim(), settings, ...(withPassword ? { password } : {}) };
    try {
      const id = entry?.id ?? (await api.post<string>("/connections", body));
      if (entry) await api.put(`/connections/${id}`, body);
      try {
        await api.post(`/connections/${id}/test`);
        notify(`${body.name} was saved and works.`);
      } catch (e) {
        notify(`${body.name} was saved, but does not work yet. ${errorText(e)}`, true);
      }
      onClose();
    } catch (e) {
      setError(e);
      setBusy(false);
    }
  };
  const server = "host" in settings ? settings : null;
  const set = (changes: Partial<ServerSettings>) => server && setSettings({ ...server, ...changes });
  return (
    <Dialog
      title={entry ? `Connection ${entry.name}` : "Add a connection"}
      onClose={onClose}
      onSubmit={() => void save()}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" kind="primary" disabled={busy}>
            {busy ? "Testing…" : "Save and test"}
          </Button>
        </>
      }
    >
      <TextField label="Name" value={name} onChange={setName} required autoComplete="off" />
      <Field label="Kind">
        {(ids) => (
          <Select
            {...ids}
            value={settings.type}
            options={KINDS}
            onChange={(kind) => setSettings(entry?.settings?.type === kind ? entry.settings : blank(kind))}
          />
        )}
      </Field>
      {server && (
        <>
          <div className="columns">
            <TextField
              label="Server"
              value={server.host}
              onChange={(host) => set({ host })}
              required
              spellCheck={false}
            />
            <TextField
              label="Port"
              type="number"
              min={1}
              max={65535}
              value={String(server.port)}
              onChange={(port) => set({ port: Number(port) })}
              required
            />
          </div>
          <TextField
            label="Database"
            value={server.database}
            onChange={(database) => set({ database })}
            required
            spellCheck={false}
          />
          {settings.type === "sqlserver" && (
            <p>
              Use a login that can only read. SQL Server cannot limit a single query to reading, so a query can change
              whatever this login may change.
            </p>
          )}
          <div className="columns">
            <TextField
              label="Database user"
              value={server.user}
              onChange={(user) => set({ user })}
              required
              autoComplete="off"
              spellCheck={false}
            />
            <TextField
              label="Password"
              type="password"
              value={password}
              onChange={setPassword}
              autoComplete="new-password"
              placeholder={entry ? "Unchanged" : ""}
            />
          </div>
          <Field label="Encryption">
            {(ids) => (
              <Select
                {...ids}
                value={server.tls}
                options={[
                  ["prefer", "Use it if the server can"],
                  ["require", "Always"],
                  ["verify", "Always, and check the certificate"],
                  ["disable", "Never"],
                ]}
                onChange={(tls) => set({ tls })}
              />
            )}
          </Field>
        </>
      )}
      {settings.type === "sqlite" && (
        <TextField
          label="Path on the server"
          hint="It has to be inside a folder listed in REPORTER_SQLITE_DIRS."
          value={settings.path}
          onChange={(path) => setSettings({ type: "sqlite", path })}
          required
          spellCheck={false}
        />
      )}
      {settings.type === "sqlite_file" && (
        <ContentPicker
          list="files"
          label="Database file"
          folderId=""
          kinds={["sqlite", "sqlite3", "db"]}
          value={settings.file}
          onChange={(file) => setSettings({ type: "sqlite_file", file })}
        />
      )}
      <ErrorNote error={error} />
    </Dialog>
  );
}

function GrantsDialog({ entry, onClose }: { entry: ConnectionEntry; onClose: () => void }) {
  const users = useQuery({ queryKey: ["users"], queryFn: () => api.get<User[]>("/users") });
  const groups = useQuery({ queryKey: ["groups"], queryFn: () => api.get<UserGroup[]>("/groups") });
  const grants = useQuery({
    queryKey: ["connection-grants", entry.id],
    queryFn: () => api.get<ConnectionGrants>(`/connections/${entry.id}/grants`),
    gcTime: 0,
  });
  const [changed, setChanged] = useState<ConnectionGrants | null>(null);
  const [error, setError] = useState<unknown>(null);
  const chosen = changed ?? grants.data ?? { users: [], groups: [] };
  const people = (users.data ?? []).filter((u) => u.role === "designer" && !u.disabled);
  const choices = (title: string, kind: keyof ConnectionGrants, list: { id: string; name: string }[]) =>
    list.length > 0 && (
      <fieldset>
        <legend>{title}</legend>
        {list.map(({ id, name }) => (
          <Checkbox
            key={id}
            label={name}
            checked={chosen[kind].includes(id)}
            onChange={(on) =>
              setChanged({ ...chosen, [kind]: on ? [...chosen[kind], id] : chosen[kind].filter((o) => o !== id) })
            }
          />
        ))}
      </fieldset>
    );
  return (
    <Dialog
      title={`Who can use ${entry.name}`}
      onClose={onClose}
      onSubmit={() => api.put(`/connections/${entry.id}/grants`, chosen).then(onClose, setError)}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" kind="primary" disabled={!grants.isSuccess}>
            Save
          </Button>
        </>
      }
    >
      <p className="muted">
        These people, and the designers in these groups, can use everything the connection's login can read. With
        permission to write code they can also write SQL. Others can still use it through shared datasets and reports.
      </p>
      <ErrorNote error={users.error ?? groups.error ?? grants.error ?? error} />
      {users.isSuccess && people.length === 0 && <p>There are no designers yet.</p>}
      {choices("Groups", "groups", groups.data ?? [])}
      {choices(
        "Designers",
        "users",
        people.map((p) => ({ id: p.id, name: p.display_name })),
      )}
    </Dialog>
  );
}
