import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Plus, Trash2 } from "lucide-react";
import { useState } from "react";
import { Link } from "react-router";
import { api } from "../api";
import { shortDate, useFolders } from "../session";
import type { ApiKey, Folder } from "../types";
import {
  Button,
  Checkbox,
  ConfirmDialog,
  ErrorNote,
  Field,
  IconButton,
  List,
  ListRow,
  Select,
  useTitle,
} from "../ui";
import { Command, KeyDialog } from "./keys";

/** Keys with which other programs run reports. */
export function ApiKeys() {
  useTitle("API keys");
  const queries = useQueryClient();
  const [making, setMaking] = useState(false);
  const [ending, setEnding] = useState<ApiKey | null>(null);
  const keys = useQuery({ queryKey: ["api-keys"], queryFn: () => api.get<ApiKey[]>("/keys") });
  const refresh = () => void queries.invalidateQueries({ queryKey: ["api-keys"] });
  const example = `curl --fail-with-body "${location.origin}/api/v1/reports/REPORT_ID/file" \\
  -H "Authorization: Bearer YOUR_KEY" \\
  --json '{"format": "pdf", "params": {}}' -o report.pdf`;
  return (
    <div className="page">
      <div className="page-head">
        <h1>API keys</h1>
        <Button icon={<Plus size={14} aria-hidden />} onClick={() => setMaking(true)}>
          New API key
        </Button>
      </div>
      <p className="muted">
        With a key, another program can run published reports as you, download the files, or show a report to the visitors
        of your website. It can do nothing else.
      </p>
      <Command
        label="Run a report"
        text={example}
        note="Put your key in place of YOUR_KEY. REPORT_ID is the last part of the address when you open the report here."
      />
      <p>
        <Link to="/help#run-reports-from-other-programs">Parameters, other formats and long reports</Link>
        <br />
        <Link to="/help#show-a-report-on-your-website">Show a report on your website</Link>
      </p>
      <ErrorNote error={keys.error} />
      {keys.data?.length === 0 && <p className="muted">There are no keys yet.</p>}
      {keys.data && keys.data.length > 0 && (
        <List title="Your keys" heads={["Name", "Folders", "Last used", "Ends"]}>
          {keys.data.map((k) => (
            <ListRow
              key={k.id}
              title={k.name}
              cells={[
                k.folders ? k.folders.join(", ") || "None that you can open" : "All",
                k.last_used_at ? shortDate(k.last_used_at) : "Never",
                shortDate(k.expires_at),
              ]}
              actions={
                <IconButton label={`Delete the key ${k.name}`} onClick={() => setEnding(k)}>
                  <Trash2 size={16} aria-hidden />
                </IconButton>
              }
            />
          ))}
        </List>
      )}
      {making && (
        <NewKey
          onClose={() => {
            setMaking(false);
            refresh();
          }}
        />
      )}
      {ending && (
        <ConfirmDialog
          title={`Delete the key ${ending.name}?`}
          action="Delete key"
          onConfirm={async () => {
            await api.delete(`/keys/${ending.id}`);
            refresh();
          }}
          onClose={() => setEnding(null)}
        >
          <p>Programs that use it can no longer run reports. This cannot be undone.</p>
        </ConfirmDialog>
      )}
    </div>
  );
}

const REACH = [
  ["all", "Every report that I can run"],
  ["some", "Only reports in some folders"],
] as const;

function NewKey({ onClose }: { onClose: () => void }) {
  const folders = useFolders();
  const [reach, setReach] = useState<(typeof REACH)[number][0]>("all");
  const [chosen, setChosen] = useState<string[]>([]);
  return (
    <KeyDialog
      path="/keys"
      power={reach === "all" ? "run every report that you can run" : "run the reports in these folders as you"}
      more={{ folders: reach === "all" ? null : chosen }}
      onClose={onClose}
    >
      <Field label="Can run">{(ids) => <Select {...ids} value={reach} options={REACH} onChange={setReach} />}</Field>
      {reach === "some" && (
        <fieldset>
          <legend>Folders</legend>
          <div className="stack tight">
            <span className="hint">Each one includes the folders inside it.</span>
            <ErrorNote error={folders.error} />
            {paths(folders.data ?? []).map(([id, path]) => (
              <Checkbox
                key={id}
                label={path}
                checked={chosen.includes(id)}
                onChange={(on) => setChosen(on ? [...chosen, id] : chosen.filter((c) => c !== id))}
              />
            ))}
          </div>
        </fieldset>
      )}
    </KeyDialog>
  );
}

/** Folders with the names of those above them, because names can repeat. */
function paths(folders: Folder[]): [id: string, path: string][] {
  const known = new Map(folders.map((f) => [f.id, f]));
  const path = (f: Folder): string => {
    const parent = f.parent_id ? known.get(f.parent_id) : undefined;
    return parent ? `${path(parent)} / ${f.name}` : f.name;
  };
  return folders.map((f): [string, string] => [f.id, path(f)]).sort((a, b) => a[1].localeCompare(b[1]));
}
