import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { api } from "../api";
import { BRAND } from "../brand";
import { setMe } from "../session";
import { clearResult, lastResult, startAddress, useSso } from "../sso";
import type { User } from "../types";
import { BrandIcon } from "../ui/BrandIcon";
import { Button, canSubmit, Checkbox, ErrorNote, Field, Logo, useTitle } from "../ui";

export function SignIn() {
  const queries = useQueryClient();
  const [error, setError] = useState<unknown>(() => {
    const result = lastResult();
    return result?.error ? new Error(result.text) : null;
  });
  const [busy, setBusy] = useState(false);
  const [show, setShow] = useState(false);
  const sso = useSso();
  useTitle("Sign in");
  return (
    <main className="sign-in">
      <div className="crop">
        <h1>
          <Logo size={26} /> {BRAND}
        </h1>
        <form
          className="stack"
          onSubmit={async (e) => {
            e.preventDefault();
            if (!canSubmit(e)) return;
            const form = new FormData(e.currentTarget);
            setBusy(true);
            setError(null);
            clearResult();
            try {
              await api.post("/session", {
                username: form.get("username"),
                password: form.get("password"),
              });
              setMe(queries, await api.get<User>("/me"));
            } catch (problem) {
              setError(problem);
              setBusy(false);
            }
          }}
        >
          <Field label="Username">
            {(ids) => (
              <input
                {...ids}
                name="username"
                autoComplete="username"
                autoCapitalize="none"
                autoCorrect="off"
                spellCheck={false}
                required
                autoFocus
              />
            )}
          </Field>
          <Field label="Password">
            {(ids) => (
              <input
                {...ids}
                name="password"
                type={show ? "text" : "password"}
                autoComplete="current-password"
                required
              />
            )}
          </Field>
          <Checkbox label="Show password" checked={show} onChange={setShow} />
          <ErrorNote error={error} />
          <Button type="submit" kind="primary" disabled={busy}>
            {busy ? "Signing in…" : "Sign in"}
          </Button>
        </form>
        {sso.length > 0 && (
          <>
            <p className="or">or</p>
            <div className="stack tight">
              {sso.map(({ provider, name }) => (
                <Button
                  key={provider}
                  href={startAddress(provider, location.pathname + location.search)}
                  icon={<BrandIcon provider={provider} />}
                >
                  {`Sign in with ${name}`}
                </Button>
              ))}
            </div>
          </>
        )}
      </div>
    </main>
  );
}
