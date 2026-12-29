// The days a month grid shows: whole weeks from Monday.
import { addDays, startOfWeek } from "./dates";

export const firstOfMonth = (d: Date) => new Date(d.getFullYear(), d.getMonth(), 1);
export const shiftMonth = (d: Date, n: number) => new Date(d.getFullYear(), d.getMonth() + n, 1);

/** Six weeks, so the grid keeps its height while paging through the months. */
export function monthGrid(month: Date): Date[] {
  const first = startOfWeek(firstOfMonth(month));
  return Array.from({ length: 42 }, (_, i) => addDays(first, i));
}
