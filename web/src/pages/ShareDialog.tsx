import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { api } from "../api";
import type { Access, Folder, Guest } from "../types";
import { Button, Dialog, ErrorNote, Select } from "../ui";

const LEVELS = [
  ["", "No access"],
  ["view", "Can run reports"],
  ["edit", "Can design reports"],
  ["manage", "Can publish and invite"],
] as const;

const INHERITED: Record<Access, string> = {
  view: "can run reports",
  edit: "can design reports",
  manage: "can publish and invite",
};

/** Invites people and groups to a folder. */
export function ShareDialog({ folder, onClose }: { folder: Folder; onClose: () => void }) {
  const queries = useQueryClient();
  const guests = useQuery({
    queryKey: ["guests", folder.id],
    queryFn: () => api.get<Guest[]>(`/folders/${folder.id}/grants`),
    gcTime: 0,
  });
  const [changed, setChanged] = useState<Record<string, "" | Access>>({});
  const [error, setError] = useState<unknown>(null);
  const list = guests.data ?? [];
  const save = async () => {
    const changes = list
      .filter((g) => g.id in changed)
      .map((g) => ({ kind: g.kind, id: g.id, access: changed[g.id] || null }));
    try {
      await api.post(`/folders/${folder.id}/grants`, changes);
      // People can change their own access too.
      void queries.invalidateQueries({ queryKey: ["folders"] });
      onClose();
    } catch (e) {
      setError(e);
    }
  };
  const section = (title: string, kind: Guest["kind"]) => {
    const rows = list.filter((g) => g.kind === kind);
    if (rows.length === 0) return null;
    return (
      <fieldset>
        <legend>{title}</legend>
        <div className="stack tight">
          {rows.map((g) => (
            <div key={g.id} className="row">
              <label className="grow" htmlFor={`access-${g.id}`}>
                {g.name}
                {g.username && g.username !== g.name && <span className="hint"> {g.username}</span>}
                {g.inherited && (
                  <span className="hint">
                    {" "}
                    From a folder above: {INHERITED[g.viewer ? "view" : g.inherited]}
                  </span>
                )}
              </label>
              <div>
                <Select
                  id={`access-${g.id}`}
                  value={changed[g.id] ?? (g.viewer && g.access ? "view" : (g.access ?? ""))}
                  // Viewers can only run reports, whatever a folder says.
                  options={g.viewer ? LEVELS.slice(0, 2) : LEVELS}
                  onChange={(access) => setChanged({ ...changed, [g.id]: access })}
                />
              </div>
            </div>
          ))}
        </div>
      </fieldset>
    );
  };
  return (
    <Dialog
      title={`Who can use ${folder.name}`}
      onClose={onClose}
      onSubmit={() => void save()}
      dirty={Object.keys(changed).length > 0}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" kind="primary" disabled={!guests.isSuccess}>
            Save
          </Button>
        </>
      }
    >
      <p className="muted">
        This also covers the folders inside. The strongest access counts, whether it is a person's own or that of a
        group. Viewers in a group can only run reports. Administrators can always do everything.
      </p>
      <ErrorNote error={guests.error ?? error} />
      {guests.isSuccess && list.length === 0 && <p>There is nobody else yet. An administrator can add people.</p>}
      {section("Groups", "group")}
      {section("People", "user")}
    </Dialog>
  );
}
