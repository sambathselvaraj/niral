import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Plus } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import { useUser } from "../session";
import type { Role, User } from "../types";
import { Button, Checkbox, Dialog, ErrorNote, Field, Select, TextField, useTitle } from "../ui";

const ROLES = [
  ["viewer", "Viewer: runs reports"],
  ["designer", "Designer: makes reports"],
  ["admin", "Administrator: manages everything"],
] as const satisfies readonly (readonly [Role, string])[];

export function People() {
  useTitle("People");
  const queries = useQueryClient();
  const [editing, setEditing] = useState<User | "new" | null>(null);
  const users = useQuery({ queryKey: ["users"], queryFn: () => api.get<User[]>("/users") });
  return (
    <main className="page">
      <div className="page-head">
        <h1>People</h1>
        <Button kind="primary" onClick={() => setEditing("new")}>
          <Plus size={14} aria-hidden /> Add a person
        </Button>
      </div>
      <ErrorNote error={users.error} />
      {users.data && (
        <div className="table-wrap">
          <table className="list">
            <thead>
              <tr>
                <th scope="col">Name</th>
                <th scope="col">Username</th>
                <th scope="col">Role</th>
                <th scope="col">Code</th>
                <td />
              </tr>
            </thead>
            <tbody>
              {users.data.map((u) => (
                <tr key={u.id}>
                  <th scope="row">
                    {u.display_name} {u.disabled && <span className="tag bad">Turned off</span>}
                  </th>
                  <td>{u.username}</td>
                  <td>{ROLES.find(([r]) => r === u.role)?.[1].split(":")[0]}</td>
                  <td>{u.role === "admin" || (u.role === "designer" && u.can_write_code) ? "Can write queries and scripts" : ""}</td>
                  <td className="actions">
                    <Button kind="quiet" onClick={() => setEditing(u)} aria-label={`Edit ${u.display_name}`}>
                      Edit
                    </Button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      {editing && (
        <PersonDialog
          user={editing === "new" ? null : editing}
          onClose={() => {
            setEditing(null);
            void queries.invalidateQueries({ queryKey: ["users"] });
          }}
        />
      )}
    </main>
  );
}

function PersonDialog({ user, onClose }: { user: User | null; onClose: () => void }) {
  const me = useUser();
  const [username, setUsername] = useState(user?.username ?? "");
  const [displayName, setDisplayName] = useState(user?.display_name ?? "");
  const [role, setRole] = useState<Role>(user?.role ?? "viewer");
  const [code, setCode] = useState(user?.can_write_code ?? false);
  const [disabled, setDisabled] = useState(user?.disabled ?? false);
  const [password, setPassword] = useState("");
  const [error, setError] = useState<unknown>(null);
  const save = async () => {
    const shared = { display_name: displayName.trim(), role, can_write_code: role === "designer" && code };
    try {
      if (user) await api.put(`/users/${user.id}`, { ...shared, disabled, ...(password ? { password } : {}) });
      else await api.post("/users", { ...shared, username: username.trim(), password });
      onClose();
    } catch (e) {
      setError(e);
    }
  };
  return (
    <Dialog
      title={user ? user.display_name : "Add a person"}
      onClose={onClose}
      onSubmit={() => void save()}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" kind="primary">
            {user ? "Save" : "Add person"}
          </Button>
        </>
      }
    >
      <TextField label="Name" value={displayName} onChange={setDisplayName} required autoComplete="off" />
      {!user && (
        <TextField
          label="Username"
          hint="Used to sign in"
          value={username}
          onChange={setUsername}
          required
          autoComplete="off"
          autoCapitalize="none"
          spellCheck={false}
        />
      )}
      <Field label="Role">
        {(ids) => <Select {...ids} value={role} options={ROLES} onChange={setRole} disabled={user?.id === me.id} />}
      </Field>
      {role === "designer" && (
        <Checkbox label="Can write database queries and scripts" checked={code} onChange={setCode} />
      )}
      <TextField
        label={user ? "New password" : "Password"}
        hint={user ? "Leave empty to keep the current one. A new one signs them out everywhere." : "At least 10 characters. They can change it later."}
        type="password"
        minLength={10}
        required={!user}
        autoComplete="new-password"
        value={password}
        onChange={setPassword}
      />
      {user && user.id !== me.id && (
        <Checkbox label="Turned off: cannot sign in" checked={disabled} onChange={setDisabled} />
      )}
      <ErrorNote error={error} />
    </Dialog>
  );
}
