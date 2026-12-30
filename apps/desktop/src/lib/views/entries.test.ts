import { describe, expect, test } from "vitest";
import type { CalItem } from "../api";
import { actions, entriesOn, readable } from "./entries";

const at = (d: number, h: number) => new Date(2027, 2, d, h).toISOString();
const item = (x: Partial<CalItem>): CalItem => ({
  uid: "u", kind: "event", title: "", location: "", start: at(10, 9), end: at(10, 10), all_day: false, busy: true, account: "private",
  origin: "local", encrypted: true, pinned: false, fixed: false, recurring: false, editable: true, invited: false, task_uid: null, status: "", done: false,
  lines_done: 0, lines_total: 0, next_line: null, day: null, ...x,
});
const now = new Date(2027, 2, 10, 12);
const of = (x: Partial<CalItem>) => actions(item(x), new Date(item(x).start), now);

describe("actions", () => {
  test("task blocks can be started, paused, finished or confirmed", () => {
    const block = { kind: "block", task_uid: "t" } as const;
    expect(of({ ...block, status: "planned" })).toEqual({ play: "start", check: "finish" });
    expect(of({ ...block, status: "running" })).toEqual({ play: "pause", check: "finish" });
    expect(of({ ...block, status: "missed" })).toEqual({ play: null, check: "confirm" });
    expect(of({ ...block, status: "worked" })).toEqual({ play: null, check: null });
  });

  test("focus time can only be confirmed once it passed", () => {
    expect(of({ kind: "block", status: "planned" })).toEqual({ play: null, check: null });
    expect(of({ kind: "block", status: "missed" })).toEqual({ play: null, check: "confirm" });
  });

  test("own events can be checked off once they began, others not at all", () => {
    expect(of({})).toEqual({ play: null, check: "check" });
    expect(of({ done: true })).toEqual({ play: null, check: "uncheck" });
    expect(of({ start: at(10, 15), end: at(10, 16) })).toEqual({ play: null, check: null });
    expect(of({ origin: "google" })).toEqual({ play: null, check: null });
    expect(of({ kind: "state" })).toEqual({ play: null, check: null });
  });
});

test("readable: own events in plain text, not those that came from the provider", () => {
  expect(readable(item({ encrypted: false }))).toBe(true);
  expect(readable(item({}))).toBe(false);
  expect(readable(item({ encrypted: false, origin: "google" }))).toBe(false);
  expect(readable(item({ encrypted: false, kind: "block" }))).toBe(false);
});

describe("entriesOn", () => {
  const day = new Date(2027, 2, 10);
  test("whole days first, then by time", () => {
    const list = [item({ uid: "late", start: at(10, 18), end: at(10, 19) }), item({ uid: "early" }), item({ uid: "day", all_day: true, start: at(10, 0), end: at(11, 0) })];
    expect(entriesOn(list, day).map((i) => i.uid)).toEqual(["day", "early", "late"]);
  });

  test("what reaches into the day counts, what ends at its midnight does not", () => {
    const list = [
      item({ uid: "over", start: at(9, 22), end: at(10, 2) }),
      item({ uid: "before", start: at(9, 22), end: at(10, 0) }),
      item({ uid: "after", start: at(11, 0), end: at(11, 1) }),
      item({ uid: "point", start: at(10, 0), end: at(10, 0) }),
    ];
    expect(entriesOn(list, day).map((i) => i.uid)).toEqual(["over", "point"]);
  });
});
