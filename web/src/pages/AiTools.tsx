import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Copy, Plus, Trash2 } from "lucide-react";
import { useId, useState } from "react";
import { api } from "../api";
import { shortDate, useAi, useUser } from "../session";
import type { AiAccess } from "../types";
import {
  Button,
  ConfirmDialog,
  Dialog,
  Empty,
  ErrorNote,
  Field,
  IconButton,
  List,
  ListRow,
  Loading,
  Select,
  Tag,
  TextField,
  useTitle,
} from "../ui";
import { notify } from "../ui/announce";

const TOOLS = [
  ["claude", "Claude Code"],
  ["codex", "Codex"],
  ["agy", "Antigravity"],
  ["other", "Another tool"],
] as const;
type Tool = (typeof TOOLS)[number][0];

/** How to connect a tool, by signing in with the browser and with a key. */
function commands(tool: Tool, address: string) {
  switch (tool) {
    case "claude":
      return {
        browser: `claude mcp add --transport http niral ${address}\nclaude mcp login niral`,
        key: `claude mcp add --transport http niral ${address} --header "Authorization: Bearer YOUR_KEY"`,
      };
    case "codex":
      return {
        browser: `codex mcp add niral --url ${address}`,
        key: `export NIRAL_API_KEY=YOUR_KEY\ncodex mcp add niral --url ${address} --bearer-token-env-var NIRAL_API_KEY`,
      };
    case "agy":
      return {
        browser: `agy mcp add --type http niral ${address}`,
        key: `agy mcp add --type http -H "Authorization: Bearer YOUR_KEY" niral ${address}`,
      };
    case "other":
      return { browser: address, key: "Authorization: Bearer YOUR_KEY" };
  }
}

const NOTES: Record<Tool, string> = {
  claude: "The second command opens this app in the browser and asks you to agree.",
  codex: "It opens this app in the browser and asks you to agree. Later, use codex mcp login niral.",
  agy: "Then start agy, enter /mcp, choose niral and Authenticate. It opens this app in the browser.",
  other: "Give the tool this address, as an MCP server over HTTP. It should then open this app in the browser.",
};

export function AiTools() {
  useTitle("AI tools");
  const ai = useAi();
  const queries = useQueryClient();
  const [tool, setTool] = useState<Tool>("claude");
  const [making, setMaking] = useState(false);
  const [ending, setEnding] = useState<AiAccess | null>(null);
  const access = useQuery({ queryKey: ["ai-access"], queryFn: () => api.get<AiAccess[]>("/ai/access") });
  const refresh = () => void queries.invalidateQueries({ queryKey: ["ai-access"] });
  const address = ai.data?.mcp;
  if (ai.isPending) return <Loading>Loading…</Loading>;
  if (!address) {
    return (
      <div className="page">
        <ErrorNote error={ai.error} />
        <Empty title="AI tools cannot connect">
          <p>An administrator can turn this on, under AI. It is only for people who design reports.</p>
        </Empty>
      </div>
    );
  }
  const how = commands(tool, address);
  return (
    <div className="page">
      <div className="page-head">
        <h1>AI tools</h1>
        <Button icon={<Plus size={14} aria-hidden />} onClick={() => setMaking(true)}>
          New API key
        </Button>
      </div>
      <p className="muted">
        Tools such as Claude Code can build and change reports for you. They can do what you can do in this app, and no
        more. Every change is saved as a new version, which others only see once it is published.
      </p>
      <section className="stack">
        <h2>Connect a tool</h2>
        <Field label="Tool">{(ids) => <Select {...ids} value={tool} options={TOOLS} onChange={setTool} />}</Field>
        <Command label="Sign in with the browser" text={how.browser} note={NOTES[tool]} />
        <Command
          label="Or with an API key"
          text={how.key}
          note={
            tool === "other"
              ? "Send this header with every request. Make a key with New API key."
              : "For computers without a browser. Make a key with New API key, and put it in place of YOUR_KEY."
          }
        />
      </section>
      <ErrorNote error={access.error} />
      {access.data?.length === 0 && <p className="muted">Nothing is connected yet.</p>}
      {access.data && access.data.length > 0 && (
        <List title="What is connected" heads={["Name", "Kind", "Last used", "Ends"]}>
          {access.data.map((a) => (
            <ListRow
              key={a.id}
              title={a.name}
              cells={[
                <Tag key="kind">{a.is_key ? "API key" : "Signed in"}</Tag>,
                a.last_used_at ? shortDate(a.last_used_at) : "Never",
                shortDate(a.expires_at),
              ]}
              actions={
                <IconButton label={`End the access of ${a.name}`} onClick={() => setEnding(a)}>
                  <Trash2 size={16} aria-hidden />
                </IconButton>
              }
            />
          ))}
        </List>
      )}
      {making && (
        <KeyDialog
          onClose={() => {
            setMaking(false);
            refresh();
          }}
        />
      )}
      {ending && (
        <ConfirmDialog
          title={`End the access of ${ending.name}?`}
          action="End access"
          onConfirm={async () => {
            await api.delete(`/ai/access/${ending.id}`);
            refresh();
          }}
          onClose={() => setEnding(null)}
        >
          <p>It stops working at once. The reports that it made stay.</p>
        </ConfirmDialog>
      )}
    </div>
  );
}

async function copy(text: string) {
  try {
    await navigator.clipboard.writeText(text);
    notify("Copied.");
  } catch {
    // Browsers only allow it on pages with HTTPS.
    notify("The browser did not allow copying. Select the text and copy it yourself.", true);
  }
}

function Command({ label, text, note }: { label: string; text: string; note: string }) {
  const id = useId();
  return (
    <div className="stack tight" role="group" aria-labelledby={id}>
      <strong id={id}>{label}</strong>
      <div className="command">
        <pre tabIndex={0}>{text}</pre>
        <IconButton label={`Copy: ${label}`} onClick={() => void copy(text)}>
          <Copy size={16} aria-hidden />
        </IconButton>
      </div>
      <span className="hint">{note}</span>
    </div>
  );
}

const DAYS = [
  ["30", "30 days"],
  ["90", "90 days"],
  ["365", "1 year"],
] as const;

function KeyDialog({ onClose }: { onClose: () => void }) {
  const user = useUser();
  const [name, setName] = useState("");
  const [days, setDays] = useState<(typeof DAYS)[number][0]>("90");
  const [key, setKey] = useState<string | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const make = async () => {
    setBusy(true);
    setError(null);
    try {
      setKey(await api.post<string>("/ai/keys", { name: name.trim(), days: Number(days) }));
    } catch (e) {
      setError(e);
    }
    setBusy(false);
  };
  if (key !== null) {
    return (
      <Dialog
        key="made"
        title="Your new key"
        onClose={onClose}
        onSubmit={onClose}
        footer={
          <Button type="submit" kind="primary">
            Done
          </Button>
        }
      >
        <p>Copy it now, because it is not shown again. Whoever has it can work on reports as you.</p>
        <Field label="API key">
          {(ids) => (
            <div className="row">
              <input {...ids} className="grow" readOnly value={key} onFocus={(e) => e.target.select()} />
              <IconButton label="Copy the key" onClick={() => void copy(key)}>
                <Copy size={16} aria-hidden />
              </IconButton>
            </div>
          )}
        </Field>
      </Dialog>
    );
  }
  return (
    <Dialog
      key="new"
      title="New API key"
      size="small"
      onClose={onClose}
      onSubmit={() => void make()}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" kind="primary" disabled={busy}>
            Make the key
          </Button>
        </>
      }
    >
      <TextField
        label="Name"
        hint="So that you know later what it is for"
        value={name}
        onChange={setName}
        required
        maxLength={100}
        autoComplete="off"
        placeholder="Laptop"
      />
      <Field
        label="Lasts for"
        hint={user.has_password ? undefined : "It pauses when you have not signed in here for 12 hours"}
      >
        {(ids) => <Select {...ids} value={days} options={DAYS} onChange={setDays} />}
      </Field>
      <ErrorNote error={error} />
    </Dialog>
  );
}
