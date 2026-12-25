import { useCallback, useEffect, useState } from "react";
import { api } from "../api";
import { useUnsaved, useUser } from "../session";
import type { User } from "../types";
import { Button, Dialog, ErrorNote } from "../ui";
import { notify } from "../ui/announce";

const close = () => useUnsaved.setState({ sessionEnded: false });

/** Covers unsaved work after the session ended. Signing in here would lose it. */
export function SessionEnded() {
  const before = useUser();
  const [error, setError] = useState<unknown>(null);
  const look = useCallback(
    async (asked: boolean) => {
      try {
        const now = await api.get<User>("/me");
        // Another look may have been faster.
        if (!useUnsaved.getState().sessionEnded) return;
        if (now.id === before.id) {
          close();
          notify("You are signed in again. Save your changes now.");
        } else setError(new Error(`You are signed in as ${now.username}. Sign in as ${before.username} instead.`));
      } catch (e) {
        if (asked) setError(e);
      }
    },
    [before],
  );
  useEffect(() => {
    // Coming back from the other tab.
    const onFocus = () => void look(false);
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [look]);
  return (
    <Dialog
      title="Sign in again"
      size="small"
      onClose={close}
      onSubmit={() => void look(true)}
      footer={
        <>
          <Button type="submit">Continue</Button>
          <Button href="/" target="_blank" kind="primary" label="Sign in, in a new tab">
            Sign in
          </Button>
        </>
      }
    >
      <p>Your session has ended. Your changes are still here, but they are not saved.</p>
      <p>Sign in opens a new tab. When you are done there, come back to this one and save.</p>
      <ErrorNote error={error} />
    </Dialog>
  );
}
