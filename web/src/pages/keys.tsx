import { Copy } from "lucide-react";
import { type ReactNode, useId, useState } from "react";
import { api } from "../api";
import { useUser } from "../session";
import { Button, Dialog, ErrorNote, Field, IconButton, Select, TextField } from "../ui";
import { notify } from "../ui/announce";

async function copy(text: string) {
  try {
    await navigator.clipboard.writeText(text);
    notify("Copied.");
  } catch {
    // Browsers only allow it on pages with HTTPS.
    notify("The browser did not allow copying. Select the text and copy it yourself.", true);
  }
}

/** Something to copy into a terminal or a program. */
export function Command({ label, text, note }: { label: string; text: string; note: string }) {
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

interface KeyDialogProps {
  path: string;
  /** What somebody who has the key can do. */
  power: string;
  /** Sent along with the name and the days. */
  more?: object;
  /** Fields for that. */
  children?: ReactNode;
  onClose: () => void;
}

/** Makes an API key and shows it once. */
export function KeyDialog({ path, power, more, children, onClose }: KeyDialogProps) {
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
      setKey(await api.post<string>(path, { name: name.trim(), days: Number(days), ...more }));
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
        <p>Copy it now, because it is not shown again. Whoever has it can {power}.</p>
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
      {children}
      <ErrorNote error={error} />
    </Dialog>
  );
}
