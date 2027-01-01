import type { Imported, Problem } from "./types";

export class ApiError extends Error {
  constructor(
    message: string,
    readonly status: number,
    readonly problems: Problem[] = [],
  ) {
    super(message);
  }
}

/** Called whenever the server says the session has ended. */
let onSignedOut = () => {};
export function setSignedOutHandler(handler: () => void) {
  onSignedOut = handler;
}

/** The secret of a visitor who sees one report on another website. */
let visitor: string | null = null;
export function visitWith(secret: string | null) {
  visitor = secret;
}
export const isVisitor = () => visitor !== null;

async function send(path: string, init: RequestInit): Promise<Response> {
  let response: Response;
  try {
    if (visitor === null) response = await fetch(`/api${path}`, init);
    else {
      const headers = { ...init.headers, Authorization: `Bearer ${visitor}` };
      // Whoever is signed in here in the same browser has nothing to do with it.
      response = await fetch(`/api/embed${path}`, { ...init, headers, credentials: "omit" });
    }
  } catch (e) {
    if (e instanceof DOMException && e.name === "AbortError") throw e;
    throw new ApiError("The server cannot be reached. Check your connection.", 0);
  }
  if (response.ok) return response;
  if (response.status === 401) onSignedOut();
  const text = await response.text();
  try {
    const body = JSON.parse(text) as { error: string; problems?: Problem[] };
    throw new ApiError(sentence(body.error), response.status, body.problems);
  } catch (e) {
    if (e instanceof ApiError) throw e;
    throw new ApiError(text || `The server answered ${response.status}.`, response.status);
  }
}

/** The server writes messages without a capital or full stop. */
export function sentence(text: string): string {
  const capital = text.charAt(0).toUpperCase() + text.slice(1);
  return /[.!?]$/.test(capital) ? capital : `${capital}.`;
}

const sending = (body: unknown): RequestInit =>
  body === undefined
    ? {}
    : { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) };

async function call<T>(method: string, path: string, body?: unknown, signal?: AbortSignal) {
  const response = await send(path, {
    ...sending(body),
    method,
    signal: signal ?? null,
  });
  const text = await response.text();
  return (text ? JSON.parse(text) : undefined) as T;
}

export const api = {
  get: <T>(path: string, signal?: AbortSignal) => call<T>("GET", path, undefined, signal),
  post: <T = void>(path: string, body: unknown = {}, signal?: AbortSignal) => call<T>("POST", path, body, signal),
  put: <T = void>(path: string, body: unknown) => call<T>("PUT", path, body),
  delete: (path: string) => call<undefined>("DELETE", path),
  async upload(folderId: string, file: File) {
    const form = new FormData();
    form.append("folder_id", folderId);
    form.append("file", file);
    const response = await send("/files", { method: "POST", body: form });
    return (await response.json()) as string;
  },
  /** Converts a report from SSRS, with its shared datasets. Nothing is kept on the server. */
  async convert(files: File[]) {
    const form = new FormData();
    for (const file of files) form.append("file", file);
    const response = await send("/draft/import", { method: "POST", body: form });
    return (await response.json()) as Imported;
  },
  /** Calls `heard` with each line of an answer as it arrives. */
  async lines<T>(path: string, body: unknown, signal: AbortSignal, heard: (line: T) => void) {
    const reader = (await send(path, { signal, ...sending(body) })).body?.getReader();
    const decoder = new TextDecoder();
    let rest = "";
    for (;;) {
      const chunk = await reader?.read();
      if (!chunk || chunk.done) return;
      const lines = (rest + decoder.decode(chunk.value, { stream: true })).split("\n");
      rest = lines.pop() ?? "";
      // The server sends empty lines to keep the connection open.
      for (const line of lines) if (line) heard(JSON.parse(line) as T);
    }
  },
  /** A file. With a body, it is made from that. */
  async bytes(path: string, signal: AbortSignal, body?: unknown) {
    return (await send(path, { signal, ...sending(body) })).arrayBuffer();
  },
};

export function errorText(error: unknown): string {
  if (error instanceof ApiError && error.problems.length > 0) {
    return error.problems.map(problemText).join("\n");
  }
  return error instanceof Error ? error.message : String(error);
}

export function problemText(p: Problem): string {
  const where = p.line > 0 ? ` (line ${p.line}, column ${p.column})` : "";
  return `${p.component ? `${p.component}: ` : ""}${p.message}${where}`;
}
