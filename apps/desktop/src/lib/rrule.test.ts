// Recurrence editor: RRULE building, parsing and the Google-style suggestions.
// January 2026 starts on a Thursday: the 22nd is its fourth Thursday, the 29th
// its fifth and last, the 25th its fourth and last Sunday.
import { afterEach, describe, expect, test } from "vitest";
import { i18n } from "./i18n/index.svelte";
import {
  build,
  defaultForm,
  describeForm,
  describeRule,
  firstDays,
  matchSuggestion,
  monthlyLabel,
  parse,
  suggestions,
  weekOfMonth,
  weekdayIndex,
  weekdayName,
  type RuleForm,
} from "./rrule";

afterEach(() => i18n.set("en"));

const thu22 = new Date(2026, 0, 22, 9);
const thu29 = new Date(2026, 0, 29, 9);
const sun25 = new Date(2026, 0, 25, 9);

/** The default form for `start` with some fields changed. */
const form = (start: Date, patch: Partial<RuleForm>): RuleForm => ({ ...defaultForm(start), ...patch });

describe("weekdays", () => {
  test("are counted from Monday", () => {
    expect(weekdayIndex(new Date(2026, 0, 19))).toBe(0); // Monday
    expect(weekdayIndex(sun25)).toBe(6);
  });

  test("names follow the UI language", () => {
    expect(weekdayName(0)).toBe("Monday");
    expect(weekdayName(6, "short")).toBe("Sun");
    i18n.set("de");
    expect(weekdayName(3)).toBe("Donnerstag");
  });
});

describe("weekOfMonth", () => {
  test("counts the occurrences of a weekday in its month", () => {
    expect(weekOfMonth(new Date(2026, 0, 1))).toEqual({ nth: 1, last: false });
    expect(weekOfMonth(new Date(2026, 0, 7))).toEqual({ nth: 1, last: false });
    expect(weekOfMonth(new Date(2026, 0, 8))).toEqual({ nth: 2, last: false });
    expect(weekOfMonth(thu22)).toEqual({ nth: 4, last: false });
  });

  test("knows the fifth occurrence is always the last", () => {
    expect(weekOfMonth(thu29)).toEqual({ nth: 5, last: true });
    expect(weekOfMonth(new Date(2026, 0, 31))).toEqual({ nth: 5, last: true });
  });

  test("knows a fourth occurrence can be the last", () => {
    expect(weekOfMonth(sun25)).toEqual({ nth: 4, last: true });
    // February 2026 has exactly four of every weekday.
    expect(weekOfMonth(new Date(2026, 1, 28))).toEqual({ nth: 4, last: true });
  });

  test("handles a leap day", () => {
    expect(weekOfMonth(new Date(2028, 1, 29))).toEqual({ nth: 5, last: true });
  });
});

describe("defaultForm", () => {
  test("repeats weekly on the start's weekday, without end", () => {
    const f = defaultForm(thu22);
    expect(f).toMatchObject({ freq: "WEEKLY", interval: 1, byDay: [3], monthly: "day", end: "never", count: 13 });
  });

  test("suggests an end date three months after the start", () => {
    expect(defaultForm(thu22).until).toBe("2026-04-22");
  });

  test("the suggested end date of a start on the 30th rolls over a short month", () => {
    // 30 November + 3 months is "30 February", which JavaScript turns into 2 March.
    expect(defaultForm(new Date(2026, 10, 30)).until).toBe("2027-03-02");
  });
});

describe("build", () => {
  test("weekly without chosen days repeats on the start's weekday", () => {
    expect(build(form(thu22, { byDay: [] }), thu22)).toBe("FREQ=WEEKLY;BYDAY=TH");
  });

  test("weekly days are sorted and without duplicates", () => {
    expect(build(form(thu22, { byDay: [4, 0, 2, 0] }), thu22)).toBe("FREQ=WEEKLY;BYDAY=MO,WE,FR");
  });

  test("an interval of one is left out, larger ones are whole numbers", () => {
    expect(build(form(thu22, { freq: "DAILY", interval: 1 }), thu22)).toBe("FREQ=DAILY");
    expect(build(form(thu22, { freq: "DAILY", interval: 3.7 }), thu22)).toBe("FREQ=DAILY;INTERVAL=3");
  });

  test("monthly on the day needs no BYDAY: the start's day of month is implied", () => {
    expect(build(form(thu22, { freq: "MONTHLY", monthly: "day" }), thu22)).toBe("FREQ=MONTHLY");
  });

  test("monthly on the n-th weekday uses the start's position in its month", () => {
    expect(build(form(thu22, { freq: "MONTHLY", monthly: "nth" }), thu22)).toBe("FREQ=MONTHLY;BYDAY=4TH");
    expect(build(form(thu29, { freq: "MONTHLY", monthly: "nth" }), thu29)).toBe("FREQ=MONTHLY;BYDAY=5TH");
  });

  test("monthly on the last weekday counts from the end", () => {
    expect(build(form(sun25, { freq: "MONTHLY", monthly: "last" }), sun25)).toBe("FREQ=MONTHLY;BYDAY=-1SU");
  });

  test("weekdays and monthly kinds are ignored for daily and yearly rules", () => {
    expect(build(form(thu22, { freq: "YEARLY", byDay: [0, 1], monthly: "last" }), thu22)).toBe("FREQ=YEARLY");
  });

  test("an end after a count adds COUNT", () => {
    expect(build(form(thu22, { freq: "DAILY", end: "count", count: 5 }), thu22)).toBe("FREQ=DAILY;COUNT=5");
  });

  test("a count below one is dropped, so the rule never ends", () => {
    expect(build(form(thu22, { freq: "DAILY", end: "count", count: 0 }), thu22)).toBe("FREQ=DAILY");
  });

  test("an end date adds UNTIL as a date without dashes", () => {
    expect(build(form(thu22, { freq: "DAILY", end: "until", until: "2026-06-30" }), thu22)).toBe("FREQ=DAILY;UNTIL=20260630");
  });

  test("an empty end date is dropped", () => {
    expect(build(form(thu22, { freq: "DAILY", end: "until", until: "" }), thu22)).toBe("FREQ=DAILY");
  });

  test("the count is ignored unless the end is a count", () => {
    expect(build(form(thu22, { freq: "DAILY", end: "never", count: 5 }), thu22)).toBe("FREQ=DAILY");
  });
});

describe("parse", () => {
  test("reads a weekly rule with several days", () => {
    expect(parse("FREQ=WEEKLY;BYDAY=MO,WE", thu22)).toMatchObject({ freq: "WEEKLY", byDay: [0, 2], end: "never" });
  });

  test("accepts an RRULE: prefix and parts in any order", () => {
    expect(parse("RRULE:INTERVAL=2;FREQ=DAILY", thu22)).toMatchObject({ freq: "DAILY", interval: 2 });
  });

  test("reads COUNT and UNTIL, also an UNTIL with a time", () => {
    expect(parse("FREQ=DAILY;COUNT=7", thu22)).toMatchObject({ end: "count", count: 7 });
    expect(parse("FREQ=DAILY;UNTIL=20260630T215959Z", thu22)).toMatchObject({ end: "until", until: "2026-06-30" });
  });

  test("reads the n-th and the last weekday of a month", () => {
    expect(parse("FREQ=MONTHLY;BYDAY=4TH", thu22)).toMatchObject({ freq: "MONTHLY", monthly: "nth" });
    expect(parse("FREQ=MONTHLY;BYDAY=+4TH", thu22)).toMatchObject({ monthly: "nth" });
    expect(parse("FREQ=MONTHLY;BYDAY=-1SU", sun25)).toMatchObject({ monthly: "last" });
  });

  test("reads BYMONTHDAY only when it is the start's day", () => {
    expect(parse("FREQ=MONTHLY;BYMONTHDAY=22", thu22)).toMatchObject({ monthly: "day" });
    expect(parse("FREQ=MONTHLY;BYMONTHDAY=15", thu22)).toBeNull();
  });

  test("ignores WKST and empty parts", () => {
    expect(parse("FREQ=WEEKLY;;WKST=MO;BYDAY=TH;", thu22)).toMatchObject({ freq: "WEEKLY", byDay: [3] });
  });

  test("falls back to an interval and a count of one for values that are not numbers", () => {
    expect(parse("FREQ=DAILY;INTERVAL=x", thu22)?.interval).toBe(1);
    expect(parse("FREQ=DAILY;COUNT=x", thu22)?.count).toBe(1);
  });

  test("rejects frequencies the editor cannot show", () => {
    expect(parse("FREQ=HOURLY", thu22)).toBeNull();
    expect(parse("FREQ=weekly", thu22)).toBeNull();
  });

  test("rejects parts the editor cannot show", () => {
    expect(parse("FREQ=YEARLY;BYMONTH=3", thu22)).toBeNull();
    expect(parse("FREQ=MONTHLY;BYSETPOS=-1", thu22)).toBeNull();
  });

  test("rejects unknown weekday codes and parts without a value", () => {
    expect(parse("FREQ=WEEKLY;BYDAY=MO,XX", thu22)).toBeNull();
    expect(parse("FREQ=WEEKLY;BYDAY", thu22)).toBeNull();
    expect(parse("garbage", thu22)).toBeNull();
  });

  test("an empty rule is the default form", () => {
    expect(parse("", thu22)).toEqual(defaultForm(thu22));
  });

  test("canonical rules survive a round trip through the form", () => {
    for (const r of [
      "FREQ=DAILY",
      "FREQ=DAILY;INTERVAL=2;COUNT=10",
      "FREQ=WEEKLY;BYDAY=MO,TH",
      "FREQ=WEEKLY;INTERVAL=3;BYDAY=TH;UNTIL=20261231",
      "FREQ=MONTHLY",
      "FREQ=MONTHLY;BYDAY=4TH",
      "FREQ=YEARLY;COUNT=3",
    ]) {
      expect(build(parse(r, thu22)!, thu22)).toBe(r);
    }
  });
});

describe("suggestions", () => {
  const ids = (start: Date) => suggestions(start).map((s) => s.id);

  test("an ordinary n-th weekday offers monthly on that n-th weekday", () => {
    expect(ids(thu22)).toEqual(["daily", "weekly", "monthlyNth", "yearly", "weekdays"]);
  });

  test("a fifth weekday offers only monthly on the last one", () => {
    expect(ids(thu29)).toEqual(["daily", "weekly", "monthlyLast", "yearly", "weekdays"]);
  });

  test("a fourth weekday that is also the last offers both", () => {
    expect(ids(sun25)).toEqual(["daily", "weekly", "monthlyNth", "monthlyLast", "yearly", "weekdays"]);
  });

  test("rules and labels describe the start", () => {
    const s = Object.fromEntries(suggestions(sun25).map((x) => [x.id, x]));
    expect(s.weekly).toEqual({ id: "weekly", label: "Weekly on Sunday", rrule: "FREQ=WEEKLY;BYDAY=SU" });
    expect(s.monthlyNth).toEqual({ id: "monthlyNth", label: "Monthly on the fourth Sunday", rrule: "FREQ=MONTHLY;BYDAY=4SU" });
    expect(s.monthlyLast).toEqual({ id: "monthlyLast", label: "Monthly on the last Sunday", rrule: "FREQ=MONTHLY;BYDAY=-1SU" });
    expect(s.yearly.label).toBe("Annually on 25 January");
    expect(s.weekdays.rrule).toBe("FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR");
  });

  test("labels follow the UI language", () => {
    i18n.set("de");
    const labels = suggestions(sun25).map((s) => s.label);
    expect(labels).toContain("Monatlich am letzten Sonntag");
    expect(labels).toContain("Jährlich am 25. Januar");
  });

  test("every suggestion is a rule the editor can show again", () => {
    for (const start of [thu22, thu29, sun25]) {
      for (const s of suggestions(start)) expect(matchSuggestion(s.rrule, start)).toBe(s.id);
    }
  });
});

describe("matchSuggestion", () => {
  test("recognises a suggestion written differently", () => {
    expect(matchSuggestion("FREQ=WEEKLY", thu22)).toBe("weekly");
    expect(matchSuggestion("RRULE:FREQ=WEEKLY;BYDAY=FR,MO,TU,WE,TH", thu22)).toBe("weekdays");
    expect(matchSuggestion("FREQ=WEEKLY;INTERVAL=1;BYDAY=TH", thu22)).toBe("weekly");
  });

  test("weekly on another weekday than the start's is custom", () => {
    expect(matchSuggestion("FREQ=WEEKLY;BYDAY=MO", thu22)).toBeNull();
  });

  test("an interval or an end makes a rule custom", () => {
    expect(matchSuggestion("FREQ=WEEKLY;INTERVAL=2", thu22)).toBeNull();
    expect(matchSuggestion("FREQ=DAILY;COUNT=5", thu22)).toBeNull();
    expect(matchSuggestion("FREQ=DAILY;UNTIL=20260601", thu22)).toBeNull();
  });

  test("monthly on the day of month is custom, since it is not suggested", () => {
    expect(matchSuggestion("FREQ=MONTHLY", thu22)).toBeNull();
  });

  test("a rule the editor cannot show matches nothing", () => {
    expect(matchSuggestion("FREQ=HOURLY", thu22)).toBeNull();
  });
});

describe("monthlyLabel", () => {
  test("names the day of month, the n-th or the last weekday", () => {
    expect(monthlyLabel("day", sun25)).toBe("Monthly on day 25");
    expect(monthlyLabel("nth", sun25)).toBe("Monthly on the fourth Sunday");
    expect(monthlyLabel("last", sun25)).toBe("Monthly on the last Sunday");
  });

  test("calls a fifth weekday the fifth", () => {
    expect(monthlyLabel("nth", thu29)).toBe("Monthly on the fifth Thursday");
  });

  test("follows the UI language", () => {
    i18n.set("de");
    expect(monthlyLabel("day", sun25)).toBe("Monatlich am 25.");
    expect(monthlyLabel("nth", thu22)).toBe("Monatlich am vierten Donnerstag");
  });
});

// `parse` returns null for rules the editor cannot show: else `build` would
// write a different rule, and opening and saving such an event in the custom
// editor would change its recurrence.
describe("rules the editor cannot show without changing them", () => {
  test("an n-th weekday other than the start's own is not rewritten to it", () => {
    expect(parse("FREQ=MONTHLY;BYDAY=2TH", thu22)).toBeNull();
    expect(parse("FREQ=MONTHLY;BYDAY=4MO", thu22)).toBeNull();
    expect(parse("FREQ=MONTHLY;BYDAY=4TH", thu22)?.monthly).toBe("nth");
  });

  test("weekdays in a yearly rule are not dropped", () => {
    expect(parse("FREQ=YEARLY;BYDAY=MO", thu22)).toBeNull();
  });

  test("the order of the parts does not matter", () => {
    expect(parse("BYDAY=MO,WE;FREQ=WEEKLY", thu22)?.byDay).toEqual([0, 2]);
    expect(parse("BYDAY=4TH;FREQ=MONTHLY", thu22)?.monthly).toBe("nth");
  });

  test("every Monday of the month is not monthly on the start's day", () => {
    expect(parse("FREQ=MONTHLY;BYDAY=MO", thu22)).toBeNull();
  });

  test("several weekdays in a monthly rule are not monthly on the start's day", () => {
    expect(parse("FREQ=MONTHLY;BYDAY=MO,WE", thu22)).toBeNull();
  });

  test("the second to last Thursday is not the n-th Thursday", () => {
    expect(parse("FREQ=MONTHLY;BYDAY=-2TH", thu22)).toBeNull();
  });

  test("an interval between one and two does not become INTERVAL=1", () => {
    expect(build(form(thu22, { freq: "DAILY", interval: 1.5 }), thu22)).toBe("FREQ=DAILY");
  });
});

describe("describeForm", () => {
  const cases: [Partial<RuleForm>, Date, string, string][] = [
    [{ freq: "DAILY" }, thu22, "Daily", "Täglich"],
    [{ freq: "WEEKLY", interval: 2, byDay: [1, 3], end: "count", count: 10 }, thu22, "Every 2 weeks on Tuesday and Thursday, 10 times", "Alle 2 Wochen am Dienstag und Donnerstag, 10-mal"],
    [{ freq: "MONTHLY" }, thu22, "Monthly on day 22", "Monatlich am 22."],
    [{ freq: "MONTHLY", monthly: "last" }, thu29, "Monthly on the last Thursday", "Monatlich am letzten Donnerstag"],
    [{ freq: "YEARLY", end: "until", until: "2030-01-22" }, thu22, "Annually on 22 January, until 22 Jan 2030", "Jährlich am 22. Januar, bis 22.01.2030"],
  ];
  test.each(cases)("%o", (patch, start, en, de) => {
    expect(describeForm(form(start, patch), start)).toBe(en);
    i18n.set("de");
    expect(describeForm(form(start, patch), start)).toBe(de);
  });

  test("a rule the form cannot show stays as it is", () => {
    expect(describeRule("FREQ=WEEKLY;BYDAY=TH", thu22)).toBe("Weekly on Thursday");
    expect(describeRule("FREQ=MONTHLY;BYSETPOS=1", thu22)).toBe("FREQ=MONTHLY;BYSETPOS=1");
  });
});

describe("firstDays", () => {
  const days = (start: Date, patch: Partial<RuleForm>, max = 4) => firstDays(form(start, patch), start, max).map((d) => `${d.getDate()}.${d.getMonth() + 1}.`);

  test("weekly: weeks count from Monday, days before the start are left out", () => {
    expect(days(thu22, { interval: 2, byDay: [1, 3] })).toEqual(["22.1.", "3.2.", "5.2.", "17.2."]);
    // The start itself does not count when its weekday is not chosen, as in the core.
    expect(days(thu22, { byDay: [0] }, 2)).toEqual(["26.1.", "2.2."]);
  });

  test("monthly: months without the day are skipped", () => {
    expect(days(new Date(2026, 0, 31, 9), { freq: "MONTHLY" })).toEqual(["31.1.", "31.3.", "31.5.", "31.7."]);
    expect(days(thu22, { freq: "MONTHLY", monthly: "nth" })).toEqual(["22.1.", "26.2.", "26.3.", "23.4."]);
    expect(days(sun25, { freq: "MONTHLY", monthly: "last" })).toEqual(["25.1.", "22.2.", "29.3.", "26.4."]);
  });

  test("yearly: 29 February falls on the 28th in other years", () => {
    expect(firstDays(form(new Date(2028, 1, 29), { freq: "YEARLY" }), new Date(2028, 1, 29), 2)).toEqual([new Date(2028, 1, 29), new Date(2029, 1, 28)]);
  });

  test("ends after a number or on a day, that day included", () => {
    expect(days(thu22, { freq: "DAILY", end: "count", count: 2 })).toEqual(["22.1.", "23.1."]);
    expect(days(thu22, { freq: "DAILY", end: "until", until: "2026-01-24" }, 9)).toEqual(["22.1.", "23.1.", "24.1."]);
  });
});
