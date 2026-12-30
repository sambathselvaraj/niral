import { type QueryClient, useQuery } from "@tanstack/react-query";
import { useEffect } from "react";
import { create } from "zustand";
import { api, ApiError } from "./api";
import type { AiInfo, Folder, User } from "./types";

/** The signed-in person, or null. */
export function useMe() {
  return useQuery({
    queryKey: ["me"],
    staleTime: Infinity,
    retry: false,
    queryFn: async () => {
      try {
        return await api.get<User>("/me");
      } catch (e) {
        if (e instanceof ApiError && e.status === 401) return null;
        throw e;
      }
    },
  });
}

/** Someone signed in or out. Nothing the last person saw may be left over. */
export function setMe(queries: QueryClient, user: User | null) {
  // The page follows this one entry, so it is changed in place and not dropped.
  queries.setQueryData(["me"], user);
  queries.removeQueries({ predicate: (query) => query.queryKey[0] !== "me" });
}

/** How much on the page is not saved, and whether the session ended in the meantime. */
export const useUnsaved = create(() => ({ count: 0, sessionEnded: false }));

/** Keeps the page open when the session ends, for as long as `unsaved` is true. */
export function useKeepOpen(unsaved: boolean) {
  useEffect(() => {
    if (!unsaved) return;
    useUnsaved.setState((s) => ({ count: s.count + 1 }));
    return () => useUnsaved.setState((s) => ({ count: s.count - 1 }));
  }, [unsaved]);
}

/** The server no longer knows this session. */
export function endSession(queries: QueryClient) {
  if (useUnsaved.getState().count > 0) useUnsaved.setState({ sessionEnded: true });
  else setMe(queries, null);
}

/** For pages that are only shown while signed in. */
export function useUser(): User {
  const { data } = useMe();
  if (!data) throw new Error("not signed in");
  return data;
}

export const canWriteCode = (user: User) => user.role === "admin" || user.can_write_code;

/** Whether reports can be made and changed there. */
export const canDesign = (folder: Folder | undefined) => folder !== undefined && folder.access !== "view";

/** Whether reports can be published and deleted there, and others invited. */
export const canManage = (folder: Folder | undefined) => folder?.access === "manage";

export function useFolders() {
  return useQuery({ queryKey: ["folders"], queryFn: () => api.get<Folder[]>("/folders") });
}

/** What an administrator turned on for AI. */
export function useAi() {
  return useQuery({ queryKey: ["ai"], queryFn: () => api.get<AiInfo>("/ai") });
}

export function shortDate(iso: string) {
  return new Date(iso).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
}
