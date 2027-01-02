import { describe, expect, it } from "vitest";
import type { EventDto, Meeting } from "./api";
import { asEvent, endShown, endStored, fromEvent, meetingOf, notices, sameHours, toCancel, toggleDay } from "./meetings";

const event = (start: Date, minutes: number): EventDto => ({
  uid: "", title: "One-on-one", location: "", notes: "", account: "work", repeat: "", busy: true, encrypt: true, fixed: false, all_day: false,
  start: start.toISOString(), end: new Date(start.getTime() + minutes * 60_000).toISOString(),
  attendees: [{ address: "mailto:Kim@X.org", name: "Kim", status: "", resource: false, optional: false }],
});
const week = (over: object) => ({ event: "e", monday: "2027-02-01", start: null, skipped: null, news: false, question: null, ...over });
const meeting = (weeks: object[]): Meeting => ({ ...fromEvent(event(new Date(2027, 1, 2, 14, 0), 45), "Europe/Berlin"), uid: "m", weeks: weeks.map(week) });

describe("a meeting from an event", () => {
  it("takes time, length and guests as the best time of every week", () => {
    const m = fromEvent(event(new Date(2027, 1, 2, 14, 0), 45), "Europe/Berlin");
    expect([m.best_day, m.best_at, m.minutes, m.first]).toEqual([1, "14:00", 45, "2027-02-02"]);
    expect(m.guests).toEqual([{ address: "kim@x.org", name: "Kim", optional: false }]);
    expect(m.allowed.map((h) => h.day)).toEqual([0, 1, 2, 3, 4]);
  });
  it("allows the day it was typed on, and no impossible length", () => {
    const m = fromEvent(event(new Date(2027, 1, 6, 9, 30), 0), "Europe/Berlin");
    expect(m.allowed.map((h) => h.day)).toEqual([0, 1, 2, 3, 4, 5]);
    expect(m.minutes).toBe(30);
  });
});

describe("the allowed hours", () => {
  it("are one range only if all days share it", () => {
    const a = [{ day: 0, from: "09:00", to: "16:00" }, { day: 1, from: "09:00", to: "16:00" }];
    expect(sameHours(a)).toEqual({ from: "09:00", to: "16:00" });
    expect(sameHours([...a, { day: 2, from: "10:00", to: "16:00" }])).toBeNull();
    expect(sameHours([])).toBeNull();
  });
  it("go on and off by day, in order", () => {
    const a = toggleDay([{ day: 3, from: "10:00", to: "12:00" }], 1);
    expect(a).toEqual([{ day: 1, from: "10:00", to: "12:00" }, { day: 3, from: "10:00", to: "12:00" }]);
    expect(toggleDay(a, 3).map((h) => h.day)).toEqual([1]);
  });
  it("can end at midnight", () => {
    expect([endShown("24:00"), endStored("00:00"), endStored("16:00")]).toEqual(["00:00", "24:00", "16:00"]);
  });
});

describe("notices", () => {
  it("name decisions first, then skipped weeks, and nothing else", () => {
    const m = meeting([{ event: "a", skipped: "no_slot", news: true }, { event: "b", start: "2027-02-09T13:00:00Z" }, { event: "c", start: "2027-02-16T13:00:00Z", question: "declined" }, { event: "d", skipped: "asked" }]);
    expect(notices([m]).map((n) => n.week.event)).toEqual(["c", "a"]);
    expect(meetingOf([m], "b")?.uid).toBe("m");
    expect(meetingOf([m], "")).toBeUndefined();
    expect(toCancel(m, new Date("2027-02-10T00:00:00Z"))).toBe(1);
  });
});

describe("choosing a time myself", () => {
  it("is an ordinary event with the same guests, never in the past", () => {
    const m = meeting([]);
    const e = asEvent(m, week({}), new Date(2027, 0, 30, 12));
    expect(new Date(e.start)).toEqual(new Date(2027, 1, 2, 14, 0));
    expect([e.invite, e.attendees?.[0].address, e.uid]).toEqual(["open", "mailto:kim@x.org", ""]);
    expect(new Date(asEvent(m, week({}), new Date(2027, 1, 4, 12)).start)).toEqual(new Date(2027, 1, 5, 14, 0));
  });
});
