// What a finger on the day strip wants: scroll through the day, or go to another
// one. Pure, so it can be tested without a touch screen. All distances in pixels,
// positive to the right and down; times in milliseconds.

/** Shorter than this, a finger has no direction yet. */
const SLOP = 10;
/** A day changes only if the finger went at least this far sideways … */
const MIN_DISTANCE = 40;
/** … and this many times as far sideways as up or down (within about 34° of level). */
const MIN_SLOPE = 1.5;
/** From this speed on (pixels per ms) a short swipe is enough for the next day. */
const FLICK = 0.3;
/** How much further the speed at the end carries a swipe. */
const CARRY_MS = 150;
/** Only the last moments count for the speed: a finger that rested has none. */
const SPEED_MS = 100;

export type Axis = "x" | "y";

/** Which way a gesture goes, or null while that is open. The browser scrolls the
 *  vertical ones (`touch-action: pan-y`), and decides at the same angle. */
export function axisOf(dx: number, dy: number): Axis | null {
  if (Math.hypot(dx, dy) < SLOP) return null;
  return Math.abs(dx) > Math.abs(dy) ? "x" : "y";
}

export interface Sample {
  x: number;
  t: number;
}

/** Adds where the finger is now and forgets what is too old for the speed. */
export function track(samples: Sample[], now: Sample): Sample[] {
  return [...samples.filter((s) => now.t - s.t <= SPEED_MS), now];
}

/** Speed when the finger leaves at the time `t`. */
export function speedOf(samples: Sample[], t: number): number {
  const recent = samples.filter((s) => t - s.t <= SPEED_MS);
  if (recent.length < 2) return 0;
  const [a, b] = [recent[0], recent[recent.length - 1]];
  return b.t > a.t ? (b.x - a.x) / (b.t - a.t) : 0;
}

/** How many days on (negative: back) a swipe by `dx`, `dy` goes, at most `max`;
 *  0 if it was not clearly sideways. `speed` is that at the end, `col` a day's width. */
export function daysSwiped(dx: number, dy: number, speed: number, col: number, max: number): number {
  if (Math.abs(dx) < MIN_DISTANCE || Math.abs(dx) < MIN_SLOPE * Math.abs(dy)) return 0;
  const on = Math.sign(-dx);
  const flick = Math.abs(speed) >= FLICK && Math.sign(speed) === Math.sign(dx);
  const days = on * Math.round((on * -(dx + speed * CARRY_MS)) / col);
  // Taken back at the end: not past where the strip was.
  const far = Math.min(Math.max(on * days, flick ? 1 : 0), max);
  return far === 0 ? 0 : on * far;
}
