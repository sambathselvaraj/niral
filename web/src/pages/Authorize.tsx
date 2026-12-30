import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useLocation } from "react-router";
import { api } from "../api";
import { BRAND } from "../brand";
import { useUser } from "../session";
import type { AiRequest } from "../types";
import { Button, ErrorNote, Loading, Logo, useTitle } from "../ui";

/** Asks whether an AI tool may work for the person. Tools send people here to sign in. */
export function Authorize() {
  useTitle("Connect an AI tool");
  const user = useUser();
  const { search } = useLocation();
  const request = useQuery({
    queryKey: ["ai-request", search],
    queryFn: () => api.get<AiRequest>(`/ai/request${search}`),
    retry: false,
    staleTime: Infinity,
  });
  const [error, setError] = useState<unknown>(null);
  const [answer, setAnswer] = useState<boolean | null>(null);
  const decide = async (agreed: boolean) => {
    setAnswer(agreed);
    setError(null);
    try {
      const wish = Object.fromEntries(new URLSearchParams(search));
      location.assign(await api.post<string>("/ai/request", { ...wish, agreed }));
    } catch (e) {
      setError(e);
      setAnswer(null);
    }
  };
  const asked = request.data;
  return (
    <main className="sign-in">
      <div className="crop wide">
        <h1>
          <Logo size={26} /> {BRAND}
        </h1>
        {request.isPending && <Loading>Checking the request…</Loading>}
        {request.error && (
          <>
            <p>An AI tool wanted to connect, but something about its request is not right.</p>
            <ErrorNote error={request.error} />
          </>
        )}
        {asked && (
          <>
            <h2>Let “{asked.tool}” work on reports for you?</h2>
            <p>
              You are signed in as <strong>{user.username}</strong>. The tool could do what you can do with reports:
              read, create, change, publish and delete them, and look at the tables of your databases.
            </p>
            <p>
              {asked.local ? (
                <>The access goes to a program on this computer.</>
              ) : (
                <>
                  The access goes to <strong>{asked.host}</strong>.
                </>
              )}{" "}
              Only agree if you have just started this yourself. It ends after {asked.days} days, and you can end it
              earlier under AI tools.
            </p>
            <ErrorNote error={error} />
            <div className="row end-buttons">
              <Button onClick={() => void decide(false)} disabled={answer !== null}>
                Do not connect
              </Button>
              <Button kind="primary" onClick={() => void decide(true)} disabled={answer !== null}>
                {answer ? "Connecting…" : "Connect"}
              </Button>
            </div>
            {answer !== null && (
              <p className="muted" role="status">
                You can close this page once the tool says that it is connected.
              </p>
            )}
          </>
        )}
      </div>
    </main>
  );
}
