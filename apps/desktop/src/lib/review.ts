// The week in review: focus time that was used, and what passed unused.
import type { CalItem } from "./api";
import { isFocus } from "./views/entries";

export interface Review {
  workedMin: number;
  missedMin: number;
  /** Worked time by task, the longest first. */
  worked: { title: string; min: number }[];
  /** Reserved time that passed without work, the newest first. */
  missed: CalItem[];
}

const length = (i: CalItem, now: Date) => Math.max(0, Math.round(((i.status === "running" ? now.getTime() : Date.parse(i.end)) - Date.parse(i.start)) / 60_000));

export function reviewOf(items: CalItem[], from: Date, to: Date, now: Date): Review {
  const blocks = items.filter((i) => i.kind === "block" && Date.parse(i.start) >= from.getTime() && Date.parse(i.start) < to.getTime());
  const byTask = new Map<string, { title: string; min: number }>();
  for (const b of blocks.filter((i) => i.status === "worked" || i.status === "running")) {
    // The task may be gone by now; its title stays on the block.
    const row = byTask.get(b.title) ?? { title: b.title, min: 0 };
    row.min += length(b, now);
    byTask.set(b.title, row);
  }
  const missed = blocks.filter((i) => i.status === "missed" && isFocus(i)).sort((a, b) => Date.parse(b.start) - Date.parse(a.start));
  const worked = [...byTask.values()].sort((a, b) => b.min - a.min);
  return {
    worked,
    missed,
    workedMin: worked.reduce((n, w) => n + w.min, 0),
    missedMin: missed.reduce((n, m) => n + length(m, now), 0),
  };
}
