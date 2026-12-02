import { addDays } from "../dates";

/** Days a strip renders on each side of the visible ones, so swiping can go on. */
export const STRIP_BUFFER = 7;

/** The data range a strip needs for `days` visible days from `start`. */
export function stripRange(start: Date, days: number): [Date, Date] {
  return [addDays(start, -STRIP_BUFFER), addDays(start, days + STRIP_BUFFER)];
}
