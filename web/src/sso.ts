import { useQuery } from "@tanstack/react-query";
import { api } from "./api";
import type { SsoChoice, SsoProvider, SsoResult } from "./types";

const RESULTS: Record<SsoResult, string> = {
  linked: "Your account is connected. From now on you can sign in either way.",
  expired: "That took too long, or it began in another window. Try again.",
  denied: "The sign-in was cancelled or not allowed.",
  unavailable: "This way to sign in cannot be used now. Try again later, or use a password.",
  failed:
    "The sign-in could not be confirmed. If it happens again, an administrator can find the reason in the server log.",
  wrong_domain: "This account does not belong to your organization.",
  name_taken:
    "Your username is already in use here. If you signed in with another service before, use that one again. If you have a password, sign in with it, then choose your name in the menu to connect this service.",
  in_use:
    "This sign-in already opens another account here, perhaps an empty one from the first time you used it. Ask an administrator to remove single sign-on from that account, then connect again.",
  turned_off: "Your account here is turned off. Ask an administrator.",
};

/** What the server says about an attempt, in the address it sends the browser back to. */
export function readResult(search: string): { text: string; error: boolean } | null {
  const code = new URLSearchParams(search).get("sso");
  if (!code || !Object.hasOwn(RESULTS, code)) return null;
  return { text: RESULTS[code as SsoResult], error: code !== "linked" };
}

let result = readResult(location.search);
// Otherwise loading the page again would show it again.
if (result) history.replaceState(null, "", location.pathname);

export const lastResult = () => result;
export function clearResult() {
  result = null;
}

const NONE: SsoChoice[] = [];

/** The sign-in services that are turned on. */
export function useSso() {
  const { data = NONE } = useQuery({
    queryKey: ["sso"],
    staleTime: Infinity,
    queryFn: () => api.get<SsoChoice[]>("/sso"),
  });
  return data;
}

/** Where a sign-in begins. It leads away from the app, and back to the page someone wanted. */
export const startAddress = (provider: SsoProvider, page: string) =>
  `/api/sso/start?${new URLSearchParams({ provider, to: page }).toString()}`;
