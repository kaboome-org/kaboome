// The list of calendar views and the data range a day strip asks for.
import { afterEach, describe, expect, test } from "vitest";
import { addDays } from "../dates";
import { en } from "../i18n/en";
import { VIEWS, initialView, rememberView } from "./index";
import { STRIP_BUFFER, stripRange } from "./strip";

const g = globalThis as Record<string, unknown>;

afterEach(() => {
  localStorage.clear();
  g.__narrow = false;
});

const view = (id: string) => VIEWS.find((v) => v.id === id)!;

describe("stripRange", () => {
  test("covers the visible days plus a buffer on each side", () => {
    const start = new Date(2026, 5, 10);
    expect(stripRange(start, 7)).toEqual([new Date(2026, 5, 3), new Date(2026, 5, 24)]);
    expect(STRIP_BUFFER).toBe(7);
  });

  test("is a half-open range of whole days, also over the switch to summer time", () => {
    const start = new Date(2026, 2, 30);
    const [from, to] = stripRange(start, 3);
    expect(from).toEqual(new Date(2026, 2, 23));
    expect(to).toEqual(new Date(2026, 3, 9));
    expect(from.getHours()).toBe(0);
    expect(to.getHours()).toBe(0);
  });

  test("keeps the time of day of its start", () => {
    const [from] = stripRange(new Date(2026, 5, 10, 13, 15), 1);
    expect(from).toEqual(new Date(2026, 5, 3, 13, 15));
  });
});

describe("VIEWS", () => {
  test("have unique ids and translated names", () => {
    const ids = VIEWS.map((v) => v.id);
    expect(new Set(ids).size).toBe(ids.length);
    for (const v of VIEWS) expect(en[v.label], v.id).toBeTruthy();
  });

  test("move by as many days as they show", () => {
    for (const v of VIEWS) expect(v.step, v.id).toBe(v.days);
  });

  test("ask for data covering every visible day", () => {
    const start = new Date(2026, 9, 24);
    for (const v of VIEWS) {
      const s = v.startFor(start);
      const [from, to] = v.range(s);
      expect(from.getTime(), v.id).toBeLessThanOrEqual(s.getTime());
      expect(to.getTime(), v.id).toBeGreaterThanOrEqual(addDays(s, v.days).getTime());
    }
  });

  test("the week starts on Monday, the shorter views on the day itself", () => {
    const sunday = new Date(2026, 2, 29, 18);
    expect(view("week").startFor(sunday)).toEqual(new Date(2026, 2, 23));
    expect(view("3days").startFor(sunday)).toEqual(new Date(2026, 2, 29));
    expect(view("day").startFor(sunday)).toEqual(new Date(2026, 2, 29));
    expect(view("agenda").startFor(sunday)).toEqual(new Date(2026, 2, 29));
  });
});

describe("initialView", () => {
  test("is the week on a wide screen", () => {
    expect(initialView().id).toBe("week");
  });

  test("is three days on a narrow screen", () => {
    g.__narrow = true;
    expect(initialView().id).toBe("3days");
  });

  test("is the view remembered on this device", () => {
    rememberView(view("day"));
    expect(localStorage.getItem("kaboome.view")).toBe("day");
    expect(initialView().id).toBe("day");
    g.__narrow = true;
    expect(initialView().id).toBe("day");
  });

  test("ignores a remembered view that no longer exists", () => {
    localStorage.setItem("kaboome.view", "year");
    expect(initialView().id).toBe("week");
  });

  test("falls back to the default when storage is not available", () => {
    const storage = globalThis.localStorage;
    const broken = {
      getItem: () => {
        throw new Error("denied");
      },
      setItem: () => {
        throw new Error("denied");
      },
    };
    Object.defineProperty(globalThis, "localStorage", { value: broken, configurable: true, writable: true });
    try {
      expect(() => rememberView(view("day"))).not.toThrow();
      expect(initialView().id).toBe("week");
    } finally {
      Object.defineProperty(globalThis, "localStorage", { value: storage, configurable: true, writable: true });
    }
  });
});
