import { api, isVisitor } from "../api";

/** Saves the file that a run made. */
export async function saveFile(run: string, name: string) {
  const path = `/runs/${run}/file`;
  // A link cannot send the secret of a visitor along.
  const url = isVisitor() ? URL.createObjectURL(new Blob([await api.bytes(path, new AbortController().signal)])) : null;
  const link = document.createElement("a");
  link.href = url ?? `/api${path}`;
  link.download = name;
  link.click();
  // Not at once, because some browsers are still reading it.
  if (url) setTimeout(() => URL.revokeObjectURL(url), 60_000);
}
