// What the calendar views have in common about an entry.
import type { CalItem } from "../api";

/** Reserved focus time, for no task in particular. */
export const isFocus = (i: CalItem) => i.kind === "block" && !i.task_uid;

/** An own event its provider can read: the exception, so it is marked. */
export const readable = (i: CalItem) => i.kind === "event" && i.origin === "local" && !i.encrypted;

export interface Actions {
  play: "start" | "pause" | null;
  check: "finish" | "confirm" | "check" | "uncheck" | null;
}

/** The buttons an entry carries: ▶/⏸ for task blocks still ahead or running,
 *  ✓ to finish, confirm a missed block, or check off an own event that began.
 *  `start`: of the occurrence shown. */
export function actions(i: CalItem, start: Date, now: Date): Actions {
  if (isFocus(i)) {
    // What to do in focus time is chosen when it begins (click it); passed
    // focus time can be logged afterwards.
    return { play: null, check: i.status === "missed" ? "confirm" : null };
  }
  if (i.kind === "block") {
    if (i.status === "running") return { play: "pause", check: "finish" };
    if (i.status === "planned") return { play: "start", check: "finish" };
    return { play: null, check: i.status === "missed" ? "confirm" : null };
  }
  if (i.kind === "event" && i.origin === "local" && start <= now) return { play: null, check: i.done ? "uncheck" : "check" };
  return { play: null, check: null };
}

export const CHECK_LABEL = {
  finish: "work.finishLabel",
  confirm: "work.confirmLabel",
  check: "work.checkLabel",
  uncheck: "work.uncheckLabel",
} as const;

/** The entries of one day, whole days first, then by time. */
export function entriesOn(items: CalItem[], day: Date): CalItem[] {
  const from = day.getTime();
  const to = new Date(day.getFullYear(), day.getMonth(), day.getDate() + 1).getTime();
  return items
    .filter((i) => {
      const [s, e] = [Date.parse(i.start), Date.parse(i.end)];
      // A point in time (start = end) belongs to the day it lies in.
      return s < to && (e > from || (s === e && s >= from));
    })
    .sort((a, b) => Number(b.all_day) - Number(a.all_day) || Date.parse(a.start) - Date.parse(b.start));
}
