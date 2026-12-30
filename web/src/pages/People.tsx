import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Plus } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import { useUser } from "../session";
import type { Role, User, UserGroup } from "../types";
import { Button, Checkbox, Dialog, ErrorNote, Field, List, ListRow, Select, Tag, TextField, useTitle } from "../ui";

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
  const groups = useQuery({ queryKey: ["groups"], queryFn: () => api.get<UserGroup[]>("/groups") });
  return (
    <div className="page">
      <div className="page-head">
        <h1>People</h1>
        <Button kind="primary" onClick={() => setEditing("new")} icon={<Plus size={14} aria-hidden />}>
          Add a person
        </Button>
      </div>
      <ErrorNote error={users.error ?? groups.error} />
      {users.data && (
        <List heads={["Name", "Username", "Role", "Groups", "Code"]}>
          {users.data.map((u) => (
            <ListRow
              key={u.id}
              title={
                <>
                  {u.display_name} {u.disabled && <Tag tone="bad">Turned off</Tag>}
                </>
              }
              cells={[
                u.username,
                ROLES.find(([r]) => r === u.role)?.[1].split(":")[0],
                (groups.data ?? [])
                  .filter((g) => g.members.includes(u.id))
                  .map((g) => g.name)
                  .join(", "),
                u.role === "admin" || (u.role === "designer" && u.can_write_code)
                  ? "Can write queries and scripts"
                  : "",
              ]}
              actions={
                <Button kind="quiet" onClick={() => setEditing(u)} label={`Edit ${u.display_name}`}>
                  Edit
                </Button>
              }
            />
          ))}
        </List>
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
    </div>
  );
}

function PersonDialog({ user, onClose }: { user: User | null; onClose: () => void }) {
  const me = useUser();
  const [username, setUsername] = useState(user?.username ?? "");
  const [displayName, setDisplayName] = useState(user?.display_name ?? "");
  const [role, setRole] = useState<Role>(user?.role ?? "viewer");
  const [code, setCode] = useState(user?.can_write_code ?? false);
  const [disabled, setDisabled] = useState(user?.disabled ?? false);
  const [unlink, setUnlink] = useState(false);
  const [password, setPassword] = useState("");
  const [error, setError] = useState<unknown>(null);
  const save = async () => {
    const shared = { display_name: displayName.trim(), role, can_write_code: role === "designer" && code };
    try {
      if (user) await api.put(`/users/${user.id}`, { ...shared, disabled, unlink, ...(password ? { password } : {}) });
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
        <Checkbox
          label="Can write database queries and scripts"
          detail="Without this, they can still choose tables from the connections they were given."
          checked={code}
          onChange={setCode}
        />
      )}
      <TextField
        label={user?.has_password ? "New password" : "Password"}
        hint={
          !user
            ? "At least 10 characters. They can change it later."
            : user.has_password
              ? "Leave empty to keep the current one. A new one signs them out everywhere."
              : "This person uses single sign-on. Leave empty to keep it that way."
        }
        type="password"
        minLength={10}
        required={!user || (unlink && !user.has_password)}
        autoComplete="new-password"
        value={password}
        onChange={setPassword}
      />
      {user?.linked && (
        <Checkbox
          label={user.has_password ? "Remove single sign-on" : "Remove single sign-on, which needs a password instead"}
          checked={unlink}
          onChange={setUnlink}
        />
      )}
      {user && user.id !== me.id && (
        <Checkbox label="Turned off: cannot sign in" checked={disabled} onChange={setDisabled} />
      )}
      <ErrorNote error={error} />
    </Dialog>
  );
}
