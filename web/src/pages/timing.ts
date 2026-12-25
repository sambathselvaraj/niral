import type { Timing } from "../types";

export const WEEKDAYS = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"] as const;

/** Such as "Monday and Friday at 07:00". Names the time zone only when it is not the reader's. */
export function describeTiming({ on, time, time_zone }: Timing, here = localZone()) {
  const days = () => {
    if (on.every === "day" || (on.every === "week" && on.days.length === 7)) return "Every day";
    if (on.every === "month") return on.day === 31 ? "Last day of the month" : `Day ${on.day} of the month`;
    const names = [...on.days].sort().map((d) => WEEKDAYS[d - 1] ?? "?");
    return new Intl.ListFormat("en", { type: "conjunction" }).format(names);
  };
  return `${days()} at ${time}${time_zone === here ? "" : `, ${time_zone}`}`;
}

const localZone = () => Intl.DateTimeFormat().resolvedOptions().timeZone;
