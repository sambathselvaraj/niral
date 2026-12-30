import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { Link } from "react-router";
import { api } from "../api";
import type { AiProvider, AiSettings as Settings } from "../types";
import { Button, canSubmit, Checkbox, ErrorNote, Field, Loading, Select, TextField, useTitle } from "../ui";
import { notify } from "../ui/announce";

type Service = AiProvider["provider"];
type SignIn = Extract<AiProvider, { provider: "bedrock" }>["sign_in"];

const SERVICES = [
  ["anthropic", "Anthropic (Claude)"],
  ["bedrock", "Amazon Bedrock (Claude)"],
  ["open_ai", "OpenAI"],
  ["gemini", "Google (Gemini)"],
  ["claude_code", "Claude Code on this server"],
] as const satisfies readonly (readonly [Service, string])[];

/** Models to choose from. Others can be typed in. The first one is suggested. */
const MODELS: Record<Service, readonly string[]> = {
  anthropic: ["claude-opus-5-6", "claude-sonnet-5-6", "claude-opus-5-5"],
  bedrock: ["global.anthropic.claude-opus-5-6", "global.anthropic.claude-sonnet-5-6"],
  open_ai: ["gpt-6.3-astra", "gpt-6.1-terra", "gpt-6-luna"],
  gemini: ["gemini-4-carbon", "gemini-3.8-flash"],
  claude_code: ["opus", "sonnet", "haiku"],
};

const WAYS = [
  ["api_key", "A Bedrock API key"],
  ["access_key", "The access key of an AWS user"],
  ["server", "The AWS credentials of this server"],
] as const satisfies readonly (readonly [SignIn["how"], string])[];

function blank(provider: Service): AiProvider {
  const model = MODELS[provider][0] ?? "";
  if (provider === "bedrock") return { provider, model, region: "us-east-1", sign_in: { how: "api_key" } };
  // The server fills in whose sign-in it is.
  if (provider === "claude_code") return { provider, model, person: null };
  return { provider, model };
}

export function AiSettings() {
  useTitle("AI");
  const settings = useQuery({
    queryKey: ["ai-settings"],
    queryFn: () => api.get<Settings>("/ai/settings"),
    // Must not change under what is being typed.
    staleTime: Infinity,
    gcTime: 0,
  });
  return (
    <div className="page">
      <div className="page-head">
        <h1>AI</h1>
      </div>
      <ErrorNote error={settings.error} />
      {settings.isPending && <Loading>Loading the settings…</Loading>}
      {settings.data && <SettingsForm key={settings.data.revision} stored={settings.data} />}
    </div>
  );
}

function SettingsForm({ stored }: { stored: Settings }) {
  const queries = useQueryClient();
  const [form, setForm] = useState(stored);
  const [provider, setProvider] = useState<AiProvider>(stored.provider ?? blank("anthropic"));
  const [secret, setSecret] = useState("");
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const set = (change: Partial<Settings>) => setForm((f) => ({ ...f, ...change }));
  const service = provider.provider;
  const signIn = provider.provider === "bedrock" ? provider.sign_in : null;
  const isStored =
    stored.provider?.provider === service &&
    (stored.provider.provider !== "bedrock" || JSON.stringify(stored.provider.sign_in) === JSON.stringify(signIn));
  // Without the assistant there is no need to choose a provider.
  const chosen = form.assistant_enabled || stored.provider !== null;

  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      await api.put("/ai/settings", {
        mcp_enabled: form.mcp_enabled,
        mcp_rows: form.mcp_rows,
        assistant_enabled: form.assistant_enabled,
        assistant_rows: form.assistant_rows,
        provider: chosen ? provider : null,
        ...(secret ? { secret } : {}),
        revision: stored.revision,
      });
      notify("The settings were saved.");
      void queries.invalidateQueries({ queryKey: ["ai"] });
      await queries.invalidateQueries({ queryKey: ["ai-settings"] });
    } catch (e) {
      setError(e);
    }
    setBusy(false);
  };
  const forget = async () => {
    setBusy(true);
    try {
      await api.put("/ai/settings", { ...stored, assistant_enabled: false, provider: null });
      notify("The key was deleted, and the assistant is off.");
      void queries.invalidateQueries({ queryKey: ["ai"] });
      await queries.invalidateQueries({ queryKey: ["ai-settings"] });
    } catch (e) {
      setError(e);
    }
    setBusy(false);
  };
  return (
    <form
      className="stack settings"
      onSubmit={(e) => {
        e.preventDefault();
        if (canSubmit(e)) void save();
      }}
    >
      <fieldset className="stack part">
        <legend>Tools that connect to Niral</legend>
        <p className="muted">
          People who design reports can let tools such as Claude Code, Codex and Antigravity work on them, over the
          Model Context Protocol (MCP). A tool can do what the person can do, and no more. They sign in with the browser
          or with a key that they make
          {stored.mcp_enabled && (
            <>
              {" "}
              under <Link to="/ai-tools">AI tools</Link>
            </>
          )}
          .
        </p>
        <Checkbox
          label="Let AI tools connect"
          detail={`At ${stored.address}. Turning it off stops all of them at once.`}
          checked={form.mcp_enabled}
          onChange={(mcp_enabled) => set({ mcp_enabled })}
        />
        <Checkbox
          label="Let them see rows of data"
          detail="Otherwise they get the names of tables and fields, and previews without values. What they see goes to the provider of the tool."
          checked={form.mcp_rows}
          disabled={!form.mcp_enabled}
          onChange={(mcp_rows) => set({ mcp_rows })}
        />
      </fieldset>
      <fieldset className="stack part">
        <legend>Assistant in the designer</legend>
        <p className="muted">
          Builds and changes a report by conversation. It uses your organization’s account at a provider, which charges
          for it. Messages and reports are sent there, including rows that are typed into a report.
        </p>
        <Checkbox
          label="Offer the assistant"
          detail="To everyone who can design reports"
          checked={form.assistant_enabled}
          onChange={(assistant_enabled) => set({ assistant_enabled })}
        />
        <Checkbox
          label="Let it see rows of data"
          detail="It then notices more mistakes. Otherwise it gets the names of tables and fields, and previews without values."
          checked={form.assistant_rows}
          disabled={!form.assistant_enabled}
          onChange={(assistant_rows) => set({ assistant_rows })}
        />
        {chosen && (
          <>
            <div className="columns">
              <Field label="Provider">
                {(ids) => (
                  <Select
                    {...ids}
                    value={service}
                    options={SERVICES.filter(([key]) => key !== "claude_code" || stored.claude_code)}
                    onChange={(next) => {
                      setProvider(stored.provider?.provider === next ? stored.provider : blank(next));
                      setSecret("");
                    }}
                  />
                )}
              </Field>
              <TextField
                label="Model"
                value={provider.model}
                onChange={(model) => setProvider({ ...provider, model })}
                list="ai-models"
                required
                autoComplete="off"
                autoCapitalize="none"
                spellCheck={false}
              />
              <datalist id="ai-models">
                {MODELS[service].map((m) => (
                  <option key={m} value={m} />
                ))}
              </datalist>
            </div>
            {provider.model.includes("opus-5-6") && (
              <p className="hint">
                This model needs an account that lets Anthropic keep requests for 30 days. With zero data retention, use
                claude-opus-5-5.
              </p>
            )}
            {provider.provider === "bedrock" && (
              <div className="columns">
                <TextField
                  label="AWS region"
                  value={provider.region}
                  onChange={(region) => setProvider({ ...provider, region })}
                  required
                  autoComplete="off"
                  autoCapitalize="none"
                  spellCheck={false}
                />
                <Field label="Sign in with">
                  {(ids) => (
                    <Select
                      {...ids}
                      value={provider.sign_in.how}
                      options={WAYS}
                      onChange={(how) => {
                        setProvider({ ...provider, sign_in: how === "access_key" ? { how, id: "" } : { how } });
                        setSecret("");
                      }}
                    />
                  )}
                </Field>
                {provider.sign_in.how === "access_key" && (
                  <TextField
                    label="Access key ID"
                    value={provider.sign_in.id}
                    onChange={(id) => setProvider({ ...provider, sign_in: { how: "access_key", id } })}
                    required
                    autoComplete="off"
                    autoCapitalize="none"
                    spellCheck={false}
                  />
                )}
              </div>
            )}
            {service === "claude_code" ? (
              <p className="hint">
                Uses the Claude Code that is signed in on this server, and its plan. It needs no key. Only you get the
                assistant then, because a personal plan must not be shared.
              </p>
            ) : signIn?.how === "server" ? (
              <p className="hint">
                Uses what the server finds in its environment: AWS variables, a profile, or the role of its machine or
                container.
              </p>
            ) : (
              <TextField
                label={signIn?.how === "access_key" ? "Secret access key" : "API key"}
                hint={
                  isStored && stored.secret_lost
                    ? "The stored one cannot be read any more. Enter it again."
                    : "Stored encrypted, and never shown again."
                }
                type="password"
                value={secret}
                onChange={setSecret}
                required={!isStored || stored.secret_lost}
                autoComplete="new-password"
                placeholder={isStored && !stored.secret_lost ? "Unchanged" : ""}
              />
            )}
          </>
        )}
      </fieldset>
      <ErrorNote error={error} />
      <div className="row wrap">
        <Button type="submit" kind="primary" disabled={busy}>
          {busy ? "Checking…" : "Save"}
        </Button>
        {stored.provider && (
          <Button kind="quiet" onClick={() => void forget()} disabled={busy}>
            {service === "claude_code"
              ? "Turn off the assistant and forget it"
              : "Turn off the assistant and delete its key"}
          </Button>
        )}
      </div>
    </form>
  );
}
