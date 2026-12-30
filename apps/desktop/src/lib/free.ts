// The free window (`Alarms.free_window`).
import type { CalItem } from "./api";
import { addDays, sameDay, startOfDay } from "./dates";

/** Until when the time is free, as this device sees it: a moment today, "later" (tomorrow or
 *  after, so the rest of the day), or null if nothing is planned ahead. */
export function freeEnd(end: string | null, now: Date): Date | "later" | null {
  if (end === null) return null;
  const at = new Date(end);
  return sameDay(at, now) ? at : "later";
}

/** Breaks without a real end: up to 0.3.0 "Take a break" suggested the year 9999 when nothing was
 *  planned (#263). While one lasts, Kaboome sees no free time. Nobody means such an end. */
export function endlessBreaks(items: CalItem[]): CalItem[] {
  return items.filter((i) => i.kind === "event" && i.origin === "local" && i.editable && !i.recurring && !i.all_day && i.end.startsWith("9999-"));
}

/** Where to end it instead: now if it began today, else with the day it began on. */
export function breakEnd(start: string, now: Date): Date {
  const from = new Date(start);
  if (!sameDay(from, now)) return addDays(startOfDay(from), 1);
  return new Date(Math.max(now.getTime(), from.getTime() + 60_000));
}

/** Until when "Take a break" suggests: what comes next today, else an hour, but never into
 *  what comes after midnight. */
export function breakUntil(end: string | null, now: Date): Date {
  const free = freeEnd(end, now);
  if (free instanceof Date) return free;
  const hour = now.getTime() + 3_600_000;
  return new Date(end === null ? hour : Math.min(hour, Date.parse(end)));
}
