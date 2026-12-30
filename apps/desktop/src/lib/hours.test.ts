import { expect, test } from "vitest";
import { withEnd } from "./hours";

const at = (from: string, to: string) => ({ days: [0], from, to });

test("one end moves, and the other only if the hours would make no sense", () => {
  for (const [before, end, time, after] of [
    // Within a day, and nights that are plausible: only what was chosen.
    ["09:00-17:00", "from", "08:00", "08:00-17:00"],
    ["09:00-17:00", "to", "00:00", "09:00-24:00"],
    ["06:00-22:00", "to", "23:30", "06:00-23:30"],
    ["22:00-06:00", "to", "07:00", "22:00-07:00"],
    ["18:00-23:00", "to", "02:00", "18:00-02:00"],
    // Long days into the night: whenever somebody is awake.
    ["09:00-17:00", "to", "01:00", "09:00-01:00"],
    ["08:00-17:00", "to", "01:00", "08:00-01:00"],
    ["17:00-01:00", "from", "09:00", "09:00-01:00"],
    ["09:00-01:00", "from", "09:30", "09:30-01:00"],
    ["10:00-01:00", "to", "01:30", "10:00-01:30"],
    ["10:00-12:00", "from", "22:00", "22:00-12:00"],
    // From day to night and back, whichever end comes first: the length stays.
    ["09:00-17:00", "from", "22:00", "22:00-06:00"],
    ["09:00-17:00", "to", "06:00", "22:00-06:00"],
    ["22:00-06:00", "from", "09:00", "09:00-17:00"],
    ["22:00-06:00", "to", "17:00", "09:00-17:00"],
    ["16:00-24:00", "from", "16:30", "16:30-24:00"],
    // Until midnight is 24:00, from midnight 00:00.
    ["09:00-17:00", "from", "17:00", "17:00-01:00"],
    ["08:00-16:00", "to", "08:00", "00:00-08:00"],
    ["19:00-23:00", "to", "07:00", "19:00-07:00"],
    // All day.
    ["00:00-24:00", "from", "09:00", "09:00-24:00"],
    ["00:00-24:00", "to", "00:00", "00:00-24:00"],
  ] as const) {
    const [from, to] = before.split("-");
    const next = withEnd(at(from, to), end, time);
    expect(`${next.from}-${next.to}`, `${before}, ${end} ${time}`).toBe(after);
  }
});
