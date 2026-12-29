import { expect, test } from "vitest";
import type { CalItem } from "./api";
import { reviewOf } from "./review";

const at = (d: number, h: number) => new Date(2027, 2, d, h).toISOString();
const block = (d: number, s: number, e: number, title: string, status: CalItem["status"], task_uid: string | null = "t"): CalItem => ({
  uid: `${d}-${s}`, kind: "block", title, location: "", start: at(d, s), end: at(d, e), all_day: false, busy: false, account: "private",
  origin: "local", encrypted: true, pinned: false, fixed: false, recurring: false, editable: true, invited: false, task_uid, status, done: false,
  lines_done: 0, lines_total: 0, next_line: null, day: null,
});
const [mon, nextMon, now] = [new Date(2027, 2, 8), new Date(2027, 2, 15), new Date(2027, 2, 10, 13)];

test("adds up work by task and lists focus time that passed", () => {
  const r = reviewOf(
    [
      block(8, 9, 11, "Report", "worked"),
      block(9, 9, 10, "Report", "worked"),
      block(9, 14, 17, "Slides", "worked"),
      block(9, 11, 13, "Focus time", "missed", null),
      block(8, 14, 15, "Focus time", "missed", null),
      block(11, 9, 11, "Focus time", "planned", null),
    ],
    mon, nextMon, now,
  );
  expect(r.worked).toEqual([{ title: "Report", min: 180 }, { title: "Slides", min: 180 }]);
  expect([r.workedMin, r.missedMin]).toEqual([360, 180]);
  expect(r.missed.map((m) => m.uid)).toEqual(["9-11", "8-14"]);
});

test("counts work going on up to now, and only this week", () => {
  const r = reviewOf([block(10, 12, 12, "Slides", "running"), block(7, 9, 11, "Before", "worked"), block(15, 9, 11, "After", "worked")], mon, nextMon, now);
  expect(r.worked).toEqual([{ title: "Slides", min: 60 }]);
});
