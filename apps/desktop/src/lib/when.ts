// Start and end in the editors, as `YYYY-MM-DDTHH:MM` in local time (the format
// of `<input type="datetime-local">`; see `toLocalInput`).
import { addDays, toDateInput, toLocalInput } from "./dates";

const local = (d: Date) => toLocalInput(d.toISOString());
const pad = (n: number) => String(n).padStart(2, "0");

export const dateOf = (v: string) => v.slice(0, 10);
export const timeOf = (v: string) => v.slice(11, 16);
export const minuteOfDay = (v: string) => Number(v.slice(11, 13)) * 60 + Number(v.slice(14, 16));
/** `day` (`YYYY-MM-DD`) at `min` minutes after midnight; over 1440 on the next day. */
export function momentOf(day: string, min: number): string {
  const [y, m, d] = day.split("-").map(Number);
  return local(new Date(y, m - 1, d, 0, min));
}
export const minutesBetween = (start: string, end: string) => Math.round((Date.parse(end) - Date.parse(start)) / 60_000);

export interface Span {
  start: string;
  end: string;
}

/** Moves the start; the end keeps its distance on the clock. */
export function moveStart(span: Span, start: string): Span {
  const days = Math.round((Date.parse(dateOf(span.end)) - Date.parse(dateOf(span.start))) / 86_400_000);
  const [y, m, d] = dateOf(start).split("-").map(Number);
  // Whole days and minutes apart, so a night with a clock change keeps its times.
  const endDay = toDateInput(addDays(new Date(y, m - 1, d), days));
  return { start, end: momentOf(endDay, minuteOfDay(span.end) + minuteOfDay(start) - minuteOfDay(span.start)) };
}

/** A time picked for the end: before the start it means the next day. */
export function endAt(start: string, time: string): string {
  const min = Number(time.slice(0, 2)) * 60 + Number(time.slice(3, 5));
  return momentOf(dateOf(start), min > minuteOfDay(start) ? min : min + 1440);
}

export interface TimeChoice {
  time: string;
  /** Minutes after the start, for the end of a span. */
  length: number | null;
}

/** Every quarter hour; `after`: a day's worth following that time. */
export function timeChoices(after: string | null = null): TimeChoice[] {
  const from = after === null ? 0 : Number(after.slice(0, 2)) * 60 + Number(after.slice(3, 5)) + 15;
  return Array.from({ length: after === null ? 96 : 95 }, (_, i) => {
    const m = (from + i * 15) % 1440;
    return { time: `${pad(Math.floor(m / 60))}:${pad(m % 60)}`, length: after === null ? null : (i + 1) * 15 };
  });
}
