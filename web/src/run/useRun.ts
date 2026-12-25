import { useMutation, useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { api } from "../api";
import type { Run } from "../types";

export const isActive = (run: Run | undefined) =>
  run?.status === "queued" || run?.status === "running";

/** Starts a report run and follows it until it is finished. */
export function useRun() {
  const [id, setId] = useState<string | null>(null);
  const starting = useMutation({
    mutationFn: (begin: () => Promise<string>) => begin(),
    onMutate: () => setId(null),
    onSuccess: (started) => setId(started),
  });
  const status = useQuery({
    queryKey: ["run", id],
    enabled: id !== null,
    queryFn: () => api.get<Run>(`/runs/${id}`),
    refetchInterval: (query) => (isActive(query.state.data) || !query.state.data ? 400 : false),
    staleTime: Infinity,
  });
  const run = id ? status.data : undefined;
  return {
    run,
    busy: starting.isPending || (id !== null && (!run || isActive(run))),
    error: starting.error ?? status.error,
    start: starting.mutate,
    cancel: () => void (id && api.post(`/runs/${id}/cancel`).then(() => status.refetch())),
  };
}
