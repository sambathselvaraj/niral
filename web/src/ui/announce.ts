import { create } from "zustand";

interface Message {
  id: number;
  text: string;
  error: boolean;
}

interface Announcer {
  /** Read out by screen readers, not shown. */
  spoken: string;
  messages: Message[];
}

export const useAnnouncer = create<Announcer>(() => ({ spoken: "", messages: [] }));

let next = 1;

/** Tells screen reader users about a change that others can see. */
export function announce(text: string) {
  useAnnouncer.setState({ spoken: text });
}

/** Shows a short message. Errors stay until dismissed. */
export function notify(text: string, error = false) {
  const id = next++;
  useAnnouncer.setState((s) => ({ messages: [...s.messages.slice(-3), { id, text, error }] }));
  if (!error) setTimeout(() => dismiss(id), 5000);
}

export function dismiss(id: number) {
  useAnnouncer.setState((s) => ({ messages: s.messages.filter((m) => m.id !== id) }));
}
