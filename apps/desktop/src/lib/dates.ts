// Date helpers. All display happens in the machine's local time zone, in the
// UI language (see i18n).
import { i18n } from "./i18n/index.svelte";

export const DAY_MS = 86_400_000;

export function startOfDay(d: Date): Date {
  const x = new Date(d);
  x.setHours(0, 0, 0, 0);
  return x;
}

/** Monday of the week containing `d`. */
export function startOfWeek(d: Date): Date {
  const x = startOfDay(d);
  const offset = (x.getDay() + 6) % 7;
  x.setDate(x.getDate() - offset);
  return x;
}

export function addDays(d: Date, n: number): Date {
  const x = new Date(d);
  x.setDate(x.getDate() + n);
  return x;
}

export function sameDay(a: Date, b: Date): boolean {
  return a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();
}

const cache = new Map<string, Intl.DateTimeFormat>();
/** A formatter for the current UI language (cached per language and options). */
function fmt(opts: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  const key = i18n.intl + JSON.stringify(opts);
  let f = cache.get(key);
  if (!f) cache.set(key, (f = new Intl.DateTimeFormat(i18n.intl, opts)));
  return f;
}

export const fmtTime = (d: Date) => fmt({ hour: "2-digit", minute: "2-digit" }).format(d);
export const fmtWeekday = (d: Date) => fmt({ weekday: "short" }).format(d).replace(".", "").toUpperCase();
export const fmtMonth = (d: Date) => fmt({ month: "long", year: "numeric" }).format(d);
export const fmtDayMonth = (d: Date) => fmt({ weekday: "short", day: "numeric", month: "short" }).format(d);

/** Header for a range of days: "November 2026", "Oct – Nov 2026", "Dec 2026 – Jan 2027". */
export function fmtMonthRange(from: Date, to: Date): string {
  const short = (d: Date) => fmt({ month: "short" }).format(d);
  const shortYear = (d: Date) => fmt({ month: "short", year: "numeric" }).format(d);
  if (from.getMonth() === to.getMonth() && from.getFullYear() === to.getFullYear()) return fmtMonth(from);
  if (from.getFullYear() === to.getFullYear()) return `${short(from)} – ${shortYear(to)}`;
  return `${shortYear(from)} – ${shortYear(to)}`;
}

export function fmtRange(start: Date, end: Date): string {
  return sameDay(start, end)
    ? `${fmtDayMonth(start)}, ${fmtTime(start)} – ${fmtTime(end)}`
    : `${fmtDayMonth(start)} ${fmtTime(start)} – ${fmtDayMonth(end)} ${fmtTime(end)}`;
}

export function fmtMinutes(min: number): string {
  const h = Math.floor(min / 60);
  const m = min % 60;
  if (h === 0) return `${m} min`;
  return m === 0 ? `${h} h` : `${h} h ${m} min`;
}

/** ISO string → value for `<input type="datetime-local">`. */
export function toLocalInput(iso: string | null): string {
  if (!iso) return "";
  const d = new Date(iso);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function fromLocalInput(v: string): string | null {
  return v ? new Date(v).toISOString() : null;
}

/** ISO 8601 calendar week (Monday first; week 1 contains the first Thursday). */
export function isoWeek(d: Date): number {
  const x = startOfDay(d);
  x.setDate(x.getDate() + 3 - ((x.getDay() + 6) % 7));
  const jan4 = new Date(x.getFullYear(), 0, 4);
  return 1 + Math.round(((x.getTime() - jan4.getTime()) / DAY_MS - 3 + ((jan4.getDay() + 6) % 7)) / 7);
}

/** `yyyy-mm-dd` of the local day, for `<input type="date">`. */
export function toDateInput(d: Date): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

/** Local midnight of a `yyyy-mm-dd` value. */
export function fromDateInput(v: string): Date {
  const [y, m, d] = v.split("-").map(Number);
  return new Date(y, m - 1, d);
}
