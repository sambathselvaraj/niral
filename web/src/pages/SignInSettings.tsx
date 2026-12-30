import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Copy, Pencil, Plus, Trash2 } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import type { SsoEntry, SsoOrganization, SsoSettings, ZohoRegion } from "../types";
import {
  Button,
  Checkbox,
  ConfirmDialog,
  Dialog,
  ErrorNote,
  Field,
  IconButton,
  List,
  ListRow,
  Select,
  Tag,
  TextField,
  useTitle,
} from "../ui";
import { notify } from "../ui/announce";
import { BrandIcon } from "../ui/BrandIcon";

type Service = SsoOrganization["provider"];

/** Where each service registers Niral, and what it calls the things to copy from there. */
const SERVICES: Record<Service, { name: string; console: string; place: string; id: string; secret: string }> = {
  google: {
    name: "Google",
    console: "https://console.cloud.google.com/apis/credentials",
    place: "Google Cloud, as an OAuth client of the type Web application",
    id: "Client ID",
    secret: "Client secret",
  },
  microsoft: {
    name: "Microsoft",
    console: "https://entra.microsoft.com",
    place: "Microsoft Entra, under App registrations, with the platform Web",
    id: "Application (client) ID",
    secret: "Client secret (its Value, not its Secret ID)",
  },
  zoho: {
    name: "Zoho",
    console: "https://api-console.zoho.com/",
    place: "the Zoho API Console, as a Server-based Application",
    id: "Client ID",
    secret: "Client secret",
  },
};
const ORDER = ["google", "microsoft", "zoho"] as const;

const REGIONS = [
  ["us", "United States (zoho.com)"],
  ["eu", "Europe (zoho.eu)"],
  ["in", "India (zoho.in)"],
  ["au", "Australia (zoho.com.au)"],
  ["jp", "Japan (zoho.jp)"],
  ["ca", "Canada (zohocloud.ca)"],
  ["sa", "Saudi Arabia (zoho.sa)"],
  ["uk", "United Kingdom (zoho.uk)"],
] as const satisfies readonly (readonly [ZohoRegion, string])[];

type Asking = { what: "edit" | "remove"; service: Service };

export function SignInSettings() {
  useTitle("Sign-in");
  const queries = useQueryClient();
  const [asking, setAsking] = useState<Asking | null>(null);
  const settings = useQuery({ queryKey: ["sso-settings"], queryFn: () => api.get<SsoSettings>("/sso/settings") });
  const close = () => {
    setAsking(null);
    void queries.invalidateQueries({ queryKey: ["sso-settings"] });
    void queries.invalidateQueries({ queryKey: ["sso"] });
  };
  const find = (service: Service) => settings.data?.providers.find((p) => p.organization.provider === service);
  return (
    <div className="page">
      <div className="page-head">
        <h1>Sign-in</h1>
      </div>
      <p className="muted">
        Let people sign in with the account they already have at work. The sign-in page shows only the services that are
        turned on here. Passwords keep working, so keep an administrator who has one.
      </p>
      <ErrorNote error={settings.error} />
      {settings.data && (
        <>
          <List heads={["Service", "State", "Who can sign in"]}>
            {ORDER.map((service) => {
              const { name } = SERVICES[service];
              const entry = find(service);
              return (
                <ListRow
                  key={service}
                  title={
                    <span className="row">
                      <BrandIcon provider={service} /> {name}
                    </span>
                  }
                  cells={[<State key="state" entry={entry} />, entry ? who(entry.organization) : ""]}
                  actions={
                    entry ? (
                      <>
                        <IconButton label={`Edit ${name}`} onClick={() => setAsking({ what: "edit", service })}>
                          <Pencil size={16} aria-hidden />
                        </IconButton>
                        <IconButton label={`Remove ${name}`} onClick={() => setAsking({ what: "remove", service })}>
                          <Trash2 size={16} aria-hidden />
                        </IconButton>
                      </>
                    ) : (
                      <Button
                        kind="quiet"
                        label={`Set up ${name}`}
                        icon={<Plus size={14} aria-hidden />}
                        onClick={() => setAsking({ what: "edit", service })}
                      >
                        Set up
                      </Button>
                    )
                  }
                />
              );
            })}
          </List>
          {settings.data.fixed && (
            <p className="muted">
              {settings.data.fixed} is also on the sign-in page. It is set up in the environment of the server, with
              REPORTER_OIDC_ISSUER, and can only be changed there.
            </p>
          )}
        </>
      )}
      {asking?.what === "edit" && settings.data && (
        <ServiceDialog
          service={asking.service}
          entry={find(asking.service)}
          callback={settings.data.callback}
          onClose={close}
        />
      )}
      {asking?.what === "remove" && (
        <ConfirmDialog
          title={`Remove ${SERVICES[asking.service].name}?`}
          action="Remove"
          onClose={close}
          onConfirm={() => api.delete(`/sso/settings/${asking.service}`)}
        >
          <p>
            Its client secret is deleted. People who only sign in this way cannot do so until you set it up again. To
            stop it for a while, turn it off instead.
          </p>
        </ConfirmDialog>
      )}
    </div>
  );
}

function State({ entry }: { entry: SsoEntry | undefined }) {
  if (!entry) return <Tag>Not set up</Tag>;
  if (entry.secret_lost) return <Tag tone="bad">Needs its secret again</Tag>;
  return entry.enabled ? <Tag tone="on">On</Tag> : <Tag>Off</Tag>;
}

function who(organization: SsoOrganization) {
  if (organization.provider === "microsoft") return `Tenant ${organization.tenant}`;
  return organization.domains.join(", ");
}

function blank(service: Service): SsoOrganization {
  if (service === "microsoft") return { provider: service, tenant: "" };
  if (service === "zoho") return { provider: service, region: "us", domains: [] };
  return { provider: service, domains: [] };
}

function ServiceDialog({
  service,
  entry,
  callback,
  onClose,
}: {
  service: Service;
  entry: SsoEntry | undefined;
  callback: string;
  onClose: () => void;
}) {
  const { name, console, place, id, secret: secretLabel } = SERVICES[service];
  const [enabled, setEnabled] = useState(entry?.enabled ?? true);
  const [clientId, setClientId] = useState(entry?.client_id ?? "");
  const [secret, setSecret] = useState("");
  const [organization, setOrganization] = useState(entry?.organization ?? blank(service));
  const [domains, setDomains] = useState("domains" in organization ? organization.domains.join(", ") : "");
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      await api.put("/sso/settings", {
        enabled,
        client_id: clientId.trim(),
        ...(secret ? { client_secret: secret } : {}),
        organization: "domains" in organization ? { ...organization, domains: domains.split(/[\s,;]+/) } : organization,
      });
      notify(enabled ? `People can now sign in with ${name}.` : `${name} was saved and is turned off.`);
      onClose();
    } catch (e) {
      setError(e);
      setBusy(false);
    }
  };
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(callback);
      notify("The redirect address was copied.");
    } catch {
      // Browsers only allow it on pages with HTTPS.
      notify("The browser did not allow copying. Select the address and copy it yourself.", true);
    }
  };
  return (
    <Dialog
      title={`Sign in with ${name}`}
      onClose={onClose}
      onSubmit={() => void save()}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" kind="primary" disabled={busy}>
            {busy ? "Checking…" : "Save"}
          </Button>
        </>
      }
    >
      <p>
        Register Niral in{" "}
        <a href={console} target="_blank" rel="noreferrer">
          {place}
        </a>
        . Give it this redirect address, then copy the values from there.
      </p>
      <Field label="Redirect address">
        {(ids) => (
          <div className="row">
            <input {...ids} className="grow" readOnly value={callback} onFocus={(e) => e.target.select()} />
            <IconButton label="Copy the redirect address" onClick={() => void copy()}>
              <Copy size={16} aria-hidden />
            </IconButton>
          </div>
        )}
      </Field>
      <TextField
        label={id}
        value={clientId}
        onChange={setClientId}
        required
        autoComplete="off"
        autoCapitalize="none"
        autoCorrect="off"
        spellCheck={false}
      />
      <TextField
        label={secretLabel}
        hint={
          entry?.secret_lost
            ? "The stored one cannot be read any more. Enter it again."
            : "Stored encrypted, and never shown again."
        }
        type="password"
        value={secret}
        onChange={setSecret}
        required={!entry || entry.secret_lost}
        autoComplete="new-password"
        placeholder={entry && !entry.secret_lost ? "Unchanged" : ""}
      />
      {organization.provider === "microsoft" && (
        <TextField
          label="Directory (tenant) ID"
          hint="Only accounts of this tenant can sign in."
          value={organization.tenant}
          onChange={(tenant) => setOrganization({ provider: "microsoft", tenant })}
          required
          autoComplete="off"
          autoCapitalize="none"
          autoCorrect="off"
          spellCheck={false}
          placeholder="00000000-0000-0000-0000-000000000000"
        />
      )}
      {organization.provider === "zoho" && (
        <Field label="Data center" hint="Where Zoho keeps your organization's accounts. Register Niral in the same one.">
          {(ids) => (
            <Select
              {...ids}
              value={organization.region}
              options={REGIONS}
              onChange={(region) => setOrganization({ ...organization, region })}
            />
          )}
        </Field>
      )}
      {"domains" in organization && (
        <TextField
          label="Your domains"
          hint={
            organization.provider === "google"
              ? "Only Google Workspace accounts of these domains can sign in. Separate them with commas."
              : "Only accounts with a confirmed email address at these domains can sign in. Separate them with commas."
          }
          value={domains}
          onChange={setDomains}
          required
          autoComplete="off"
          autoCapitalize="none"
          autoCorrect="off"
          spellCheck={false}
          placeholder="example.com"
        />
      )}
      <Checkbox
        label="Turned on"
        detail={`The sign-in page shows "Sign in with ${name}".`}
        checked={enabled}
        onChange={setEnabled}
      />
      <ErrorNote error={error} />
    </Dialog>
  );
}
