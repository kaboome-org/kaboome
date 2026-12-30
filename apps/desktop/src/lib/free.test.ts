import { afterEach, describe, expect, test } from "vitest";
import { freeEnd } from "./free";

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
