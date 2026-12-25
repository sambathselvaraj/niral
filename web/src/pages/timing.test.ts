import { expect, test } from "vitest";
import { describeTiming } from "./timing";

test("timings read like a sentence", () => {
  const at = { time: "07:00", time_zone: "Asia/Kolkata" };
  const text = (on: Parameters<typeof describeTiming>[0]["on"], here = "Asia/Kolkata") =>
    describeTiming({ on, ...at }, here);
  expect(text({ every: "day" })).toBe("Every day at 07:00");
  expect(text({ every: "week", days: [5, 1] })).toBe("Monday and Friday at 07:00");
  expect(text({ every: "week", days: [1, 2, 3, 4, 5, 6, 7] })).toBe("Every day at 07:00");
  expect(text({ every: "month", day: 31 })).toBe("Last day of the month at 07:00");
  expect(text({ every: "month", day: 3 }, "UTC")).toBe("Day 3 of the month at 07:00, Asia/Kolkata");
});
