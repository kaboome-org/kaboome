// The free window (`Alarms.free_window`).
import { sameDay } from "./dates";

/** Until when the time is free, as this device sees it: a moment today, "later" (tomorrow or
 *  after, so the rest of the day), or null if nothing is planned ahead. */
export function freeEnd(end: string | null, now: Date): Date | "later" | null {
  if (end === null) return null;
  const at = new Date(end);
  return sameDay(at, now) ? at : "later";
}

/** Until when "Take a break" suggests: what comes next today, else an hour, but never into
 *  what comes after midnight. */
export function breakUntil(end: string | null, now: Date): Date {
  const free = freeEnd(end, now);
  if (free instanceof Date) return free;
  const hour = now.getTime() + 3_600_000;
  return new Date(end === null ? hour : Math.min(hour, Date.parse(end)));
}
