import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { api } from "../api";
import { setMe } from "../session";
import type { User } from "../types";
import { Button, Checkbox, ErrorNote, Field, useTitle } from "../ui";

export function SignIn() {
  const queries = useQueryClient();
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const [show, setShow] = useState(false);
  useTitle("Sign in");
  return (
    <main className="sign-in">
      <h1>Sign in to Reporter</h1>
      <form
        className="stack"
        onSubmit={async (e) => {
          e.preventDefault();
          const form = new FormData(e.currentTarget);
          setBusy(true);
          setError(null);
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
    </main>
  );
}
