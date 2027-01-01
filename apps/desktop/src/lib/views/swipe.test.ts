// Scrolling through the day must not change it; a clear swipe sideways does.
import { describe, expect, test } from "vitest";
import { axisOf, daysSwiped, speedOf, track, type Sample } from "./swipe";

/** A movement of `length` at `deg` degrees from straight up. */
const slanted = (length: number, deg: number): [number, number] => {
  const r = (deg * Math.PI) / 180;
  return [length * Math.sin(r), -length * Math.cos(r)];
};
/** The day view of a phone: 390 px wide, less the time labels. */
const COL = 334;

describe("axisOf", () => {
  test("is open until the finger has moved", () => {
    expect(axisOf(0, 0)).toBeNull();
    expect(axisOf(6, 6)).toBeNull();
  });

  test("a slanted way up or down is vertical", () => {
    for (const deg of [0, 20, -20, 30, -30, 44, 150, 210]) expect(axisOf(...slanted(60, deg)), `${deg}°`).toBe("y");
  });

  test("more sideways than up is horizontal", () => {
    for (const deg of [46, 60, 90, -90, 120]) expect(axisOf(...slanted(60, deg)), `${deg}°`).toBe("x");
  });
});

describe("daysSwiped", () => {
  const days = (dx: number, dy = 0, speed = 0, col = COL, max = 1) => daysSwiped(dx, dy, speed, col, max);

  test("a fast swipe goes one day on or back", () => {
    expect(days(-80, 10, -1)).toBe(1);
    expect(days(80, 10, 1)).toBe(-1);
  });

  test("a slow one only past the middle of the day", () => {
    expect(days(-160)).toBe(0);
    expect(days(-180)).toBe(1);
    expect(days(180)).toBe(-1);
  });

  test("not if it was short or not clearly sideways, however fast", () => {
    expect(days(-39, 0, -3)).toBe(0);
    for (const deg of [20, 30, 45, 55]) expect(days(...slanted(300, deg), 3), `${deg}°`).toBe(0);
    expect(days(...slanted(300, 60), 1)).toBe(-1);
  });

  test("not if the finger went back at the end", () => {
    expect(days(-100, 0, 1)).toBe(0);
    expect(days(-100, 0, 5)).toBe(0);
  });

  test("with narrow days, as far as it went, but not further than one screen", () => {
    expect(days(-220, 0, 0, 111, 3)).toBe(2);
    expect(days(220, 0, 0, 111, 3)).toBe(-2);
    expect(days(-320, 0, -5, 111, 3)).toBe(3);
  });
});

describe("speedOf", () => {
  const run = (...points: [number, number][]) => points.reduce<Sample[]>((s, [x, t]) => track(s, { x, t }), []);

  test("is that of the last moments", () => {
    expect(speedOf(run([0, 0], [0, 200], [-20, 220], [-40, 240]), 240)).toBe(-1);
  });

  test("a finger that rested before it left has none", () => {
    expect(speedOf(run([0, 0], [-50, 50]), 400)).toBe(0);
    expect(speedOf([], 0)).toBe(0);
  });
});
