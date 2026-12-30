import { afterEach, describe, expect, test } from "vitest";
import type { CalItem } from "./api";
import { breakEnd, breakUntil, endlessBreaks, freeEnd } from "./free";

/** Of Node, where the tests run. */
declare const process: { env: Record<string, string | undefined> };
const zone = process.env.TZ;
afterEach(() => {
  if (zone === undefined) delete process.env.TZ;
  else process.env.TZ = zone;
});

describe("until when the time is free", () => {
  test("nothing planned: no end, whatever the zone", () => {
    for (const tz of ["UTC", "Europe/Berlin", "America/New_York", "Asia/Tokyo"]) {
      process.env.TZ = tz;
      expect(freeEnd(null, new Date("2026-12-30T21:08:00Z"))).toBeNull();
    }
  });

  test("today or later is up to the zone of the device", () => {
    const now = new Date("2026-12-30T21:00:00Z");
    const end = "2026-12-31T02:00:00Z";
    const seen = (tz: string) => {
      process.env.TZ = tz;
      expect(new Date(end).getTimezoneOffset(), "the zone is really set").toBe({ UTC: 0, "Europe/Berlin": -60, "America/New_York": 300, "Asia/Tokyo": -540 }[tz]);
      return freeEnd(end, now);
    };
    expect(seen("UTC")).toBe("later");
    expect(seen("Europe/Berlin")).toBe("later");
    // 16:00 and 21:00 there, and 06:00 and 11:00 on the 31st.
    expect(seen("America/New_York")).toEqual(new Date(end));
    expect(seen("Asia/Tokyo")).toEqual(new Date(end));
  });

  test("midnight is the rest of the day", () => {
    process.env.TZ = "Europe/Berlin";
    expect(freeEnd("2026-12-30T23:00:00Z", new Date("2026-12-30T21:00:00Z"))).toBe("later");
    expect(freeEnd("2026-12-30T22:59:00Z", new Date("2026-12-30T21:00:00Z"))).toBeInstanceOf(Date);
  });
});

describe("a break until the year 9999", () => {
  const item = (over: Partial<CalItem>) =>
    ({ uid: "b", kind: "event", origin: "local", editable: true, recurring: false, all_day: false, start: "2026-12-30T20:00:00Z", end: "9999-12-30T22:00:00Z", ...over }) as CalItem;

  test("only own events without a real end", () => {
    const others = [
      item({ end: "2027-12-30T22:00:00Z" }),
      item({ end: "2126-12-30T22:00:00Z" }),
      item({ origin: "google" }),
      item({ editable: false }),
      item({ kind: "state" }),
    ];
    expect(endlessBreaks([...others, item({ uid: "endless" })]).map((i) => i.uid)).toEqual(["endless"]);
  });

  test("ends now if it began today, else with its day, in every zone", () => {
    const start = "2026-12-30T20:00:00Z";
    const at = (tz: string, now: string) => {
      process.env.TZ = tz;
      return breakEnd(start, new Date(now)).toISOString();
    };
    expect(at("Europe/Berlin", "2026-12-30T21:30:00Z")).toBe("2026-12-30T21:30:00.000Z");
    expect(at("Europe/Berlin", "2027-01-04T09:00:00Z")).toBe("2026-12-30T23:00:00.000Z");
    expect(at("America/New_York", "2027-01-04T09:00:00Z")).toBe("2026-12-31T05:00:00.000Z");
    // 05:00 on the 31st in Tokyo.
    expect(at("Asia/Tokyo", "2027-01-04T09:00:00Z")).toBe("2026-12-31T15:00:00.000Z");
    expect(at("UTC", "2026-12-30T20:00:10Z"), "never before it began").toBe("2026-12-30T20:01:00.000Z");
  });
});

test("a break goes on until what comes next, at most an hour if that is another day", () => {
  process.env.TZ = "Europe/Berlin";
  const at = (now: string, end: string | null) => breakUntil(end, new Date(now)).toISOString().slice(11, 16);
  expect(at("2026-12-30T13:20:00Z", null)).toBe("14:20");
  expect(at("2026-12-30T13:20:00Z", "2026-12-30T16:00:00Z"), "today").toBe("16:00");
  expect(at("2026-12-30T13:20:00Z", "2026-12-31T08:00:00Z"), "tomorrow").toBe("14:20");
  // 23:30 in Berlin, the next one at 00:10.
  expect(at("2026-12-30T22:30:00Z", "2026-12-30T23:10:00Z")).toBe("23:10");
});
