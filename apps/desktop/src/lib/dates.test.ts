// Date helpers. The tests run in Europe/Berlin (see vite.config.ts), where
// summer time starts on 2026-03-29 (02:00 → 03:00) and ends on 2026-10-25
// (03:00 → 02:00).
import { afterEach, describe, expect, test } from "vitest";
import {
  DAY_MS,
  addDays,
  fmtDayMonth,
  fmtMinutes,
  fmtMonth,
  fmtMonthRange,
  fmtRange,
  fmtTime,
  fmtWeekday,
  fromDateInput,
  fromLocalInput,
  isoWeek,
  sameDay,
  startOfDay,
  startOfWeek,
  toDateInput,
  toLocalInput,
} from "./dates";
import { i18n } from "./i18n/index.svelte";

afterEach(() => i18n.set("en"));

test("the tests run in a time zone with daylight saving time", () => {
  expect(new Date(2026, 0, 15).getTimezoneOffset()).toBe(-60);
  expect(new Date(2026, 6, 15).getTimezoneOffset()).toBe(-120);
});

describe("startOfDay", () => {
  test("is local midnight of the same day", () => {
    const d = startOfDay(new Date(2026, 4, 12, 17, 45, 30, 500));
    expect(d).toEqual(new Date(2026, 4, 12));
  });

  test("does not change its argument", () => {
    const d = new Date(2026, 4, 12, 17, 45);
    startOfDay(d);
    expect(d.getHours()).toBe(17);
  });

  test("is midnight on the day summer time starts, an hour before UTC midnight", () => {
    const d = startOfDay(new Date(2026, 2, 29, 15));
    expect(d.getHours()).toBe(0);
    expect(d.toISOString()).toBe("2026-03-28T23:00:00.000Z");
  });
});

describe("startOfWeek", () => {
  test("is the Monday of the week", () => {
    expect(startOfWeek(new Date(2026, 2, 26, 10))).toEqual(new Date(2026, 2, 23)); // Thursday
  });

  test("of a Monday is that Monday", () => {
    expect(startOfWeek(new Date(2026, 2, 23, 23, 59))).toEqual(new Date(2026, 2, 23));
  });

  test("of a Sunday is the Monday six days before, not the next day", () => {
    expect(startOfWeek(new Date(2026, 2, 29, 12))).toEqual(new Date(2026, 2, 23));
  });

  test("goes back across a month and a year end", () => {
    expect(startOfWeek(new Date(2027, 0, 2))).toEqual(new Date(2026, 11, 28));
  });
});

describe("addDays", () => {
  test("keeps the wall clock time across the switch to summer time", () => {
    const d = addDays(new Date(2026, 2, 28, 12), 1);
    expect(d).toEqual(new Date(2026, 2, 29, 12));
    // That day is only 23 hours long.
    expect(d.getTime() - new Date(2026, 2, 28, 12).getTime()).toBe(DAY_MS - 3_600_000);
  });

  test("keeps the wall clock time across the switch back to winter time", () => {
    const d = addDays(new Date(2026, 9, 24, 9, 30), 2);
    expect(d).toEqual(new Date(2026, 9, 26, 9, 30));
  });

  test("rolls over month ends and leap days", () => {
    expect(addDays(new Date(2028, 1, 28), 1)).toEqual(new Date(2028, 1, 29));
    expect(addDays(new Date(2026, 1, 28), 1)).toEqual(new Date(2026, 2, 1));
    expect(addDays(new Date(2026, 0, 31), 1)).toEqual(new Date(2026, 1, 1));
  });

  test("goes backwards with a negative count", () => {
    expect(addDays(new Date(2026, 2, 1), -1)).toEqual(new Date(2026, 1, 28));
  });

  test("does not change its argument", () => {
    const d = new Date(2026, 2, 1);
    addDays(d, 5);
    expect(d).toEqual(new Date(2026, 2, 1));
  });
});

describe("sameDay", () => {
  test("is true for two times on the same local day", () => {
    expect(sameDay(new Date(2026, 5, 1, 0, 0), new Date(2026, 5, 1, 23, 59))).toBe(true);
  });

  test("is false for the same day of month in another month or year", () => {
    expect(sameDay(new Date(2026, 5, 1), new Date(2026, 6, 1))).toBe(false);
    expect(sameDay(new Date(2026, 5, 1), new Date(2027, 5, 1))).toBe(false);
  });

  test("compares local days, not UTC days", () => {
    // 00:30 local is still the previous day in UTC.
    expect(sameDay(new Date(2026, 5, 1, 0, 30), new Date(2026, 5, 1, 12))).toBe(true);
  });
});

describe("fmtMinutes", () => {
  test("shows minutes below an hour", () => {
    expect(fmtMinutes(0)).toBe("0 min");
    expect(fmtMinutes(45)).toBe("45 min");
  });

  test("shows whole hours without minutes", () => {
    expect(fmtMinutes(60)).toBe("1 h");
    expect(fmtMinutes(180)).toBe("3 h");
  });

  test("shows hours and minutes", () => {
    expect(fmtMinutes(90)).toBe("1 h 30 min");
    expect(fmtMinutes(61)).toBe("1 h 1 min");
  });
});

describe("datetime-local values", () => {
  test("an empty ISO value is an empty input", () => {
    expect(toLocalInput(null)).toBe("");
    expect(toLocalInput("")).toBe("");
  });

  test("an ISO time is shown in local time", () => {
    expect(toLocalInput("2026-01-15T08:05:00Z")).toBe("2026-01-15T09:05");
    expect(toLocalInput("2026-07-15T08:05:00Z")).toBe("2026-07-15T10:05");
  });

  test("a UTC time late in the evening is on the next local day", () => {
    expect(toLocalInput("2026-12-31T23:30:00Z")).toBe("2027-01-01T00:30");
  });

  test("an empty input is no time", () => {
    expect(fromLocalInput("")).toBeNull();
  });

  test("an input is read as local time", () => {
    expect(fromLocalInput("2026-03-29T12:00")).toBe("2026-03-29T10:00:00.000Z");
    expect(fromLocalInput("2026-03-28T12:00")).toBe("2026-03-28T11:00:00.000Z");
  });

  test("a time skipped by the switch to summer time moves forward an hour", () => {
    // 02:30 does not exist on that day; JavaScript reads it as 03:30 summer time.
    expect(fromLocalInput("2026-03-29T02:30")).toBe("2026-03-29T01:30:00.000Z");
  });

  test("a value round-trips through both directions", () => {
    for (const v of ["2026-01-01T00:00", "2026-10-25T01:59", "2026-06-30T23:59"]) {
      expect(toLocalInput(fromLocalInput(v))).toBe(v);
    }
  });

  test("an input that is not a date throws instead of giving a time", () => {
    // The browser only ever hands over valid values or "", so this is not reached from the UI.
    expect(() => fromLocalInput("not a date")).toThrow(RangeError);
  });
});

describe("date input values", () => {
  test("a local day is written as yyyy-mm-dd with zero padding", () => {
    expect(toDateInput(new Date(2026, 0, 5, 23, 59))).toBe("2026-01-05");
  });

  test("a value is local midnight of that day", () => {
    expect(fromDateInput("2026-03-29")).toEqual(new Date(2026, 2, 29));
    expect(fromDateInput("2026-03-29").getHours()).toBe(0);
  });

  test("a value round-trips through both directions", () => {
    for (const v of ["2026-02-28", "2028-02-29", "2026-12-31", "2026-10-25"]) {
      expect(toDateInput(fromDateInput(v))).toBe(v);
    }
  });

  test("a day past the month end rolls over into the next month", () => {
    expect(toDateInput(fromDateInput("2026-02-31"))).toBe("2026-03-03");
  });

  test("an empty value is an invalid date", () => {
    expect(Number.isNaN(fromDateInput("").getTime())).toBe(true);
  });
});

describe("isoWeek", () => {
  test("week 1 contains the first Thursday of the year", () => {
    expect(isoWeek(new Date(2026, 0, 1))).toBe(1); // a Thursday
    expect(isoWeek(new Date(2025, 11, 29))).toBe(1); // the Monday before it
  });

  test("the first days of January can belong to the last week of the year before", () => {
    expect(isoWeek(new Date(2027, 0, 1))).toBe(53); // 2026 has 53 weeks
    expect(isoWeek(new Date(2027, 0, 3))).toBe(53);
    expect(isoWeek(new Date(2027, 0, 4))).toBe(1);
    expect(isoWeek(new Date(2021, 0, 3))).toBe(53);
  });

  test("the last days of December can belong to week 1 of the next year", () => {
    expect(isoWeek(new Date(2024, 11, 30))).toBe(1);
    expect(isoWeek(new Date(2024, 11, 29))).toBe(52);
  });

  test("weeks change on Monday, also around the switches to and from summer time", () => {
    expect(isoWeek(new Date(2026, 2, 29, 23))).toBe(13);
    expect(isoWeek(new Date(2026, 2, 30, 0, 30))).toBe(14);
    expect(isoWeek(new Date(2026, 9, 25, 23))).toBe(43);
    expect(isoWeek(new Date(2026, 9, 26, 1))).toBe(44);
  });

  test("every day of a year gets the week of its Thursday", () => {
    // Cross-check against a direct count: the week's Thursday decides the year,
    // its week number is the count of Thursdays up to it.
    for (let d = new Date(2026, 0, 1); d.getFullYear() < 2028; d = addDays(d, 1)) {
      const thursday = addDays(d, 3 - ((d.getDay() + 6) % 7));
      const expected = Math.floor(dayOfYear(thursday) / 7) + 1;
      expect(isoWeek(d), toDateInput(d)).toBe(expected);
    }
  });
});

/** Days before `d` in its year (0 for Jan 1), counted in calendar days. */
function dayOfYear(d: Date): number {
  return (Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()) - Date.UTC(d.getFullYear(), 0, 1)) / DAY_MS;
}

describe("formatting", () => {
  test("times use the 24 hour clock with leading zeros in both languages", () => {
    expect(fmtTime(new Date(2026, 2, 30, 9, 5))).toBe("09:05");
    i18n.set("de");
    expect(fmtTime(new Date(2026, 2, 30, 21, 5))).toBe("21:05");
  });

  test("weekdays are short, upper case and without a trailing dot", () => {
    expect(fmtWeekday(new Date(2026, 2, 30))).toBe("MON");
    i18n.set("de");
    expect(fmtWeekday(new Date(2026, 2, 30))).toBe("MO");
  });

  test("month headers follow the UI language", () => {
    expect(fmtMonth(new Date(2026, 2, 30))).toBe("March 2026");
    i18n.set("de");
    expect(fmtMonth(new Date(2026, 2, 30))).toBe("März 2026");
  });

  test("a range within one day shows the day once", () => {
    expect(fmtDayMonth(new Date(2026, 2, 30))).toBe("Mon 30 Mar");
    expect(fmtRange(new Date(2026, 2, 30, 9), new Date(2026, 2, 30, 10, 30))).toBe("Mon 30 Mar, 09:00 – 10:30");
  });

  test("a range over several days shows both days", () => {
    expect(fmtRange(new Date(2026, 2, 30, 9), new Date(2026, 2, 31, 10, 30))).toBe("Mon 30 Mar 09:00 – Tue 31 Mar 10:30");
  });
});

describe("fmtMonthRange", () => {
  test("days within one month show that month", () => {
    expect(fmtMonthRange(new Date(2026, 10, 2), new Date(2026, 10, 8))).toBe("November 2026");
  });

  test("days over two months of one year show the year once", () => {
    expect(fmtMonthRange(new Date(2026, 9, 26), new Date(2026, 10, 1))).toBe("Oct – Nov 2026");
  });

  test("days over a year end show both years", () => {
    expect(fmtMonthRange(new Date(2026, 11, 28), new Date(2027, 0, 3))).toBe("Dec 2026 – Jan 2027");
  });

  test("the same month in different years is not one month", () => {
    expect(fmtMonthRange(new Date(2026, 0, 1), new Date(2027, 0, 1))).toBe("Jan 2026 – Jan 2027");
  });

  test("follows the UI language", () => {
    i18n.set("de");
    expect(fmtMonthRange(new Date(2026, 11, 28), new Date(2027, 0, 3))).toMatch(/^Dez\.? 2026 – Jan\.? 2027$/);
  });
});
