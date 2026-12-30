// The free window (`Alarms.free_window`).
import { sameDay } from "./dates";

/** Until when the time is free, as this device sees it: a moment today, "later" (tomorrow or
 *  after, so the rest of the day), or null if nothing is planned ahead. */
export function freeEnd(end: string | null, now: Date): Date | "later" | null {
  if (end === null) return null;
  const at = new Date(end);
  return sameDay(at, now) ? at : "later";
}
