// The hours focus time is kept to (see FocusHours.svelte).
import type { FocusHours } from "./api";

const DAY = 24 * 60;
const minutes = (t: string) => Number(t.slice(0, 2)) * 60 + Number(t.slice(3));
const text = (m: number) => `${String(Math.floor(m / 60)).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`;
/** An end at midnight is 24:00, a start 00:00. */
const asEnd = (m: number) => text(m % DAY || DAY);

/** Up to this length hours over midnight are meant, for example 08:00 to 01:00. */
const LONGEST = 17 * 60;
/** What is kept of a long day when it becomes a night. */
const KEPT = 12 * 60;

/** `h` with one end changed. An end before the start is on the next morning. If that makes
 *  a night nobody means (09:00 to 17:00, and the start becomes 22:00), or nothing at all,
 *  the other end moves along and the length stays: every step is planned with at once. */
export function withEnd(h: FocusHours, end: "from" | "to", time: string): FocusHours {
  const length = (from: number, to: number) => (to > from ? to - from : to + DAY - from);
  const [from, to] = [minutes(h.from), minutes(h.to)];
  const kept = Math.min(length(from, to), KEPT);
  const at = end === "to" ? minutes(time) || DAY : minutes(time);
  const next = end === "from" ? { from: at, to } : { from, to: at };
  if (next.to <= next.from && length(next.from, next.to) > LONGEST) {
    if (end === "from") next.to = next.from + kept;
    else next.from = (next.to - kept + DAY) % DAY;
  }
  return { ...h, from: text(next.from % DAY), to: asEnd(next.to) };
}
