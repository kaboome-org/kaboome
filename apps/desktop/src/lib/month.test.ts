import { describe, expect, test } from "vitest";
import { monthGrid, shiftMonth } from "./month";

describe("monthGrid", () => {
  test("starts on the Monday on or before the first", () => {
    expect(monthGrid(new Date(2027, 2, 17))[0]).toEqual(new Date(2027, 2, 1));
    expect(monthGrid(new Date(2026, 10, 5))[0]).toEqual(new Date(2026, 9, 26));
  });

  test("has six weeks of days without gaps, also over the change to summer time", () => {
    const days = monthGrid(new Date(2027, 2, 1));
    expect(days).toHaveLength(42);
    expect(new Set(days.map((d) => d.toDateString())).size).toBe(42);
    expect(days.every((d) => d.getHours() === 0)).toBe(true);
  });
});

test("shiftMonth never skips a short month", () => {
  expect(shiftMonth(new Date(2027, 0, 31), 1)).toEqual(new Date(2027, 1, 1));
  expect(shiftMonth(new Date(2027, 0, 31), -1)).toEqual(new Date(2026, 11, 1));
});
