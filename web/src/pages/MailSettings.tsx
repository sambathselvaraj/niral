import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import { api } from "../api";
import type { MailSecurity, MailServer, MailSettings as Settings, MicrosoftApp } from "../types";
import {
  Button,
  canSubmit,
  Checkbox,
  ConfirmDialog,
  ErrorNote,
  Field,
  Loading,
  Select,
  TextField,
  useTitle,
} from "../ui";
import { notify } from "../ui/announce";

const SECURITY = [
  ["starttls", "STARTTLS"],
  ["tls", "TLS"],
  ["none", "None, for a server on the same machine"],
] as const satisfies readonly (readonly [MailSecurity, string])[];

const SERVICES = [
  ["server", "A mail server"],
  ["microsoft", "Microsoft 365, without a password"],
] as const;

const same = (a: MicrosoftApp, b: MicrosoftApp) =>
  a.tenant.trim().toLowerCase() === b.tenant && a.client_id.trim().toLowerCase() === b.client_id;

const PORTS: Record<MailSecurity, number> = { starttls: 587, tls: 465, none: 25 };

const BLANK: MailServer = {
  host: "",
  port: PORTS.starttls,
  security: "starttls",
  user: null,
  from: "",
  domains: [],
  max_mb: 15,
  microsoft: null,
};

/** For what is not prose. */
const EXACT = { autoComplete: "off", autoCapitalize: "none", autoCorrect: "off", spellCheck: false } as const;

export function MailSettings() {
  useTitle("Email");
  const settings = useQuery({
    queryKey: ["mail-settings"],
    queryFn: () => api.get<Settings>("/mail/settings"),
    // Must not change under what is being typed.
    staleTime: Infinity,
    gcTime: 0,
  });
  return (
    <div className="page">
      <div className="page-head">
        <h1>Email</h1>
      </div>
      <ErrorNote error={settings.error} />
      {settings.isPending && <Loading>Loading the settings…</Loading>}
      {settings.data && <SettingsForm key={settings.data.revision} stored={settings.data} />}
    </div>
  );
}

function SettingsForm({ stored }: { stored: Settings }) {
  const queries = useQueryClient();
  // Whoever sets it up for the first time wants to use it.
  const [enabled, setEnabled] = useState(stored.enabled || !stored.server);
  const [server, setServer] = useState(stored.server ?? BLANK);
  const [domains, setDomains] = useState(server.domains.join(", "));
  const [password, setPassword] = useState("");
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const [removing, setRemoving] = useState(false);
  const set = (change: Partial<MailServer>) => setServer((s) => ({ ...s, ...change }));
  const { microsoft } = server;
  const user = !microsoft && server.security === "none" ? null : server.user?.trim() || null;
  const before = stored.server;
  // The server keeps a password only for the account it was entered for, and a secret only for its app.
  const isStored =
    !!before?.user &&
    !stored.secret_lost &&
    (microsoft
      ? !!before.microsoft && same(microsoft, before.microsoft)
      : !before.microsoft &&
        before.user === user &&
        before.host === server.host.trim() &&
        before.port === server.port);
  const ending = !microsoft && user && /\.office365\.com$|^smtp-mail\.outlook\.com$/i.test(server.host.trim());

  const refresh = async () => {
    void queries.invalidateQueries({ queryKey: ["mail"] });
    await queries.invalidateQueries({ queryKey: ["mail-settings"] });
  };
  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      await api.put("/mail/settings", {
        enabled,
        server: { ...server, user, domains: domains.split(/[\s,;]+/) },
        ...(user && password ? { password } : {}),
        revision: stored.revision,
      });
      notify(enabled ? "Reports can now be sent by email." : "The settings were saved, and email is turned off.");
      await refresh();
    } catch (e) {
      setError(e);
    }
    setBusy(false);
  };
  return (
    <>
      <form
        className="stack settings"
        onSubmit={(e) => {
          e.preventDefault();
          if (canSubmit(e)) void save();
        }}
      >
        <p className="muted">
          <Link to="/schedules">Schedules</Link> send reports through your mail server. Use an account of its own, and not
          that of a person. The <Link to="/admin/setup#send-reports-by-email">setup guide</Link> has the values for Google,
          Microsoft and Zoho.
        </p>
        <Checkbox
          label="Send reports by email"
          detail="While this is off, schedules wait. What was due is sent once when you turn it on again."
          checked={enabled}
          onChange={setEnabled}
        />
        <fieldset className="stack part">
          <legend>Mail server</legend>
          <Field label="Send through">
            {(ids) => (
              <Select
                {...ids}
                value={microsoft ? "microsoft" : "server"}
                options={SERVICES}
                onChange={(service) => {
                  setPassword("");
                  set({ microsoft: service === "microsoft" ? (before?.microsoft ?? { tenant: "", client_id: "" }) : null });
                }}
              />
            )}
          </Field>
          {microsoft ? (
            <>
              <p className="hint">
                An app of your organization signs in for Niral. The{" "}
                <Link to="/admin/setup#microsoft-365-without-a-password">setup guide</Link> shows how to register it and let
                it use one mailbox.
              </p>
              <TextField
                label="Mailbox"
                hint="The address that sends, such as reports@example.com."
                value={server.user ?? ""}
                onChange={(name) => set({ user: name })}
                required
                inputMode="email"
                {...EXACT}
              />
              <TextField
                label="Tenant ID"
                value={microsoft.tenant}
                onChange={(tenant) => set({ microsoft: { ...microsoft, tenant } })}
                required
                {...EXACT}
              />
              <TextField
                label="Application ID"
                value={microsoft.client_id}
                onChange={(client_id) => set({ microsoft: { ...microsoft, client_id } })}
                required
                {...EXACT}
              />
              <TextField
                label="Client secret"
                hint={
                  isStored || !before?.microsoft
                    ? "The value and not the ID. Stored encrypted, and never shown again."
                    : stored.secret_lost
                      ? "The stored one cannot be read any more. Enter it again."
                      : "Enter it again, because the tenant or application changed."
                }
                type="password"
                value={password}
                onChange={setPassword}
                required={!isStored}
                autoComplete="new-password"
                placeholder={isStored ? "Unchanged" : ""}
              />
            </>
          ) : (
            <>
              <TextField
                label="Server"
                value={server.host}
                onChange={(host) => set({ host })}
                required
                placeholder="smtp.example.com"
                {...EXACT}
              />
              <div className="columns">
                <Field label="Encryption">
                  {(ids) => (
                    <Select
                      {...ids}
                      value={server.security}
                      options={SECURITY}
                      onChange={(security) =>
                        // A port that somebody chose stays.
                        set({ security, port: server.port === PORTS[server.security] ? PORTS[security] : server.port })
                      }
                    />
                  )}
                </Field>
                <TextField
                  label="Port"
                  type="number"
                  min={1}
                  max={65535}
                  value={server.port ? String(server.port) : ""}
                  onChange={(port) => set({ port: Number(port) })}
                  required
                />
              </div>
              {server.security === "none" ? (
                <p className="hint">Without encryption Niral does not sign in, because the password would be sent unprotected.</p>
              ) : (
                <>
                  <TextField
                    label="Username"
                    hint="Often the email address. Leave it empty if the server asks for none."
                    value={server.user ?? ""}
                    onChange={(name) => set({ user: name })}
                    {...EXACT}
                  />
                  {user && (
                    <TextField
                      label="Password"
                      hint={
                        isStored || !before?.user || before.microsoft
                          ? "Stored encrypted, and never shown again."
                          : stored.secret_lost
                            ? "The stored one cannot be read any more. Enter it again."
                            : "Enter it again, because the server, port or username changed."
                      }
                      type="password"
                      value={password}
                      onChange={setPassword}
                      required={!isStored}
                      autoComplete="new-password"
                      placeholder={isStored ? "Unchanged" : ""}
                    />
                  )}
                </>
              )}
              {ending && (
                <p className="field-error">
                  Microsoft stops taking passwords for this, step by step from the end of January 2027. Choose “Microsoft 365,
                  without a password” above before that.
                </p>
              )}
            </>
          )}
        </fieldset>
        <fieldset className="stack part">
          <legend>Messages</legend>
          <TextField
            label="Sender"
            hint="A name and an address, such as Reports <reports@example.com>. Most servers want the address of the account."
            value={server.from}
            onChange={(from) => set({ from })}
            required
            maxLength={300}
            {...EXACT}
          />
          <TextField
            label="Allowed domains"
            hint="Reports can only be sent to addresses at these domains. Separate them with commas."
            value={domains}
            onChange={setDomains}
            placeholder="example.com"
            {...EXACT}
          />
          {!/[^\s,;]/.test(domains) && (
            <p className="field-error">Without a domain, designers can send reports to any address in the world.</p>
          )}
          <TextField
            label="Largest file, in MB"
            hint="Many mail servers refuse more than 20 MB or so."
            type="number"
            min={1}
            max={100}
            value={server.max_mb ? String(server.max_mb) : ""}
            onChange={(max_mb) => set({ max_mb: Number(max_mb) })}
            required
          />
        </fieldset>
        <ErrorNote error={error} />
        <div className="row wrap">
          <Button type="submit" kind="primary" disabled={busy}>
            {busy ? (enabled ? "Checking…" : "Saving…") : "Save"}
          </Button>
          {before && (
            <Button kind="quiet" onClick={() => setRemoving(true)} disabled={busy}>
              Remove the mail server
            </Button>
          )}
        </div>
      </form>
      {removing && (
        <ConfirmDialog
          title="Remove the mail server?"
          action="Remove"
          onClose={() => setRemoving(false)}
          onConfirm={async () => {
            await api.put("/mail/settings", { enabled: false, server: null, revision: stored.revision });
            notify("The mail server was removed.");
            await refresh();
          }}
        >
          <p>
            Its password or secret is deleted, and schedules wait until you set up email again. To stop them for a while, turn it
            off instead.
          </p>
        </ConfirmDialog>
      )}
    </>
  );
}
