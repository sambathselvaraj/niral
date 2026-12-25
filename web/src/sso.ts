import { useQuery } from "@tanstack/react-query";
import { api } from "./api";
import type { SsoResult } from "./types";

const RESULTS: Record<SsoResult, string> = {
  linked: "Your account is connected. From now on you can sign in either way.",
  expired: "That took too long, or it began in another window. Try again.",
  denied: "The sign-in was cancelled or not allowed.",
  unavailable: "The sign-in service cannot be reached. Try again later, or use a password.",
  failed:
    "The sign-in could not be confirmed. If it happens again, an administrator can find the reason in the server log.",
  wrong_domain: "This account does not belong to your organization.",
  name_taken:
    "Your username is already in use here. If the account is yours, sign in with your password, then choose your name in the menu to connect it.",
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

/** The name of the sign-in service, or null without one. */
export function useSso() {
  const { data = null } = useQuery({
    queryKey: ["sso"],
    staleTime: Infinity,
    queryFn: () => api.get<string | null>("/sso"),
  });
  return data;
}

/** Where a sign-in begins. It leads away from the app, and back to the page someone wanted. */
export const startAddress = (page: string) => `/api/sso/start?${new URLSearchParams({ to: page }).toString()}`;
