import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Plus, Trash2 } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import type { User, UserGroup } from "../types";
import {
  Button,
  Checkbox,
  ConfirmDialog,
  Dialog,
  Empty,
  ErrorNote,
  IconButton,
  List,
  ListRow,
  TextField,
  useTitle,
} from "../ui";

type Asking = { what: "edit"; group: UserGroup | null } | { what: "delete"; group: UserGroup };

export function Groups() {
  useTitle("Groups");
  const queries = useQueryClient();
  const [asking, setAsking] = useState<Asking | null>(null);
  const groups = useQuery({ queryKey: ["groups"], queryFn: () => api.get<UserGroup[]>("/groups") });
  const users = useQuery({ queryKey: ["users"], queryFn: () => api.get<User[]>("/users") });
  const nameOf = (id: string) => users.data?.find((u) => u.id === id)?.display_name;
  const refresh = () => void queries.invalidateQueries({ queryKey: ["groups"] });
  return (
    <div className="page">
      <div className="page-head">
        <h1>Groups</h1>
        <Button
          kind="primary"
          onClick={() => setAsking({ what: "edit", group: null })}
          icon={<Plus size={14} aria-hidden />}
        >
          Add a group
        </Button>
      </div>
      <ErrorNote error={groups.error ?? users.error} />
      {groups.data?.length === 0 && (
        <Empty title="No groups yet">
          <p>Put people in a group to invite them to folders together.</p>
        </Empty>
      )}
      {groups.data && groups.data.length > 0 && (
        <List heads={["Name", "Members"]}>
          {groups.data.map((g) => (
            <ListRow
              key={g.id}
              title={g.name}
              cells={[g.members.map(nameOf).filter(Boolean).sort().join(", ") || "Nobody"]}
              actions={
                <>
                  <Button
                    kind="quiet"
                    onClick={() => setAsking({ what: "edit", group: g })}
                    label={`Edit ${g.name}`}
                    disabled={!users.isSuccess}
                  >
                    Edit
                  </Button>
                  <IconButton label={`Delete ${g.name}`} onClick={() => setAsking({ what: "delete", group: g })}>
                    <Trash2 size={16} aria-hidden />
                  </IconButton>
                </>
              }
            />
          ))}
        </List>
      )}
      {asking?.what === "edit" && (
        <GroupDialog
          group={asking.group}
          people={users.data ?? []}
          onSaved={refresh}
          onClose={() => setAsking(null)}
        />
      )}
      {asking?.what === "delete" && (
        <ConfirmDialog
          title={`Delete ${asking.group.name}?`}
          action="Delete"
          onClose={() => setAsking(null)}
          onConfirm={() => api.delete(`/groups/${asking.group.id}`).then(refresh)}
        >
          <p>
            Its members stay, but lose the folders and connections they have only through this group. Report conditions
            that name it no longer find anyone.
          </p>
        </ConfirmDialog>
      )}
    </div>
  );
}

function GroupDialog({
  group,
  people,
  onSaved,
  onClose,
}: {
  group: UserGroup | null;
  people: User[];
  onSaved: () => void;
  onClose: () => void;
}) {
  const [name, setName] = useState(group?.name ?? "");
  const [members, setMembers] = useState(group?.members ?? []);
  const [error, setError] = useState<unknown>(null);
  const save = async () => {
    const form = { name: name.trim(), members };
    try {
      if (group) await api.put(`/groups/${group.id}`, form);
      else await api.post("/groups", form);
      onSaved();
      onClose();
    } catch (e) {
      setError(e);
    }
  };
  // Those who are turned off are only shown where they can be taken out.
  const listed = people.filter((p) => !p.disabled || group?.members.includes(p.id));
  return (
    <Dialog
      title={group ? group.name : "Add a group"}
      onClose={onClose}
      onSubmit={() => void save()}
      dirty={name !== (group?.name ?? "") || members !== (group?.members ?? members)}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" kind="primary" disabled={!name.trim()}>
            {group ? "Save" : "Add group"}
          </Button>
        </>
      }
    >
      <TextField
        label="Name"
        {...(group ? { hint: "Conditions in reports that use the old name have to be changed too." } : {})}
        value={name}
        onChange={setName}
        required
        autoComplete="off"
      />
      <fieldset>
        <legend>Members</legend>
        {listed.map((p) => (
          <Checkbox
            key={p.id}
            label={p.disabled ? `${p.display_name} (turned off)` : p.display_name}
            {...(p.username !== p.display_name ? { detail: p.username } : {})}
            checked={members.includes(p.id)}
            onChange={(on) => setMembers(on ? [...members, p.id] : members.filter((id) => id !== p.id))}
          />
        ))}
      </fieldset>
      <ErrorNote error={error} />
    </Dialog>
  );
}
