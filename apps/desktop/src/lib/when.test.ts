// Times in the editors (the tests run in Europe/Berlin).
import { describe, expect, test } from "vitest";
import { endAt, minutesBetween, momentOf, moveStart, timeChoices } from "./when";

describe("moveStart", () => {
  test("keeps the length when the time or the day changes", () => {
    const span = { start: "2027-03-10T09:00", end: "2027-03-10T10:30" };
    expect(moveStart(span, "2027-03-10T14:15")).toEqual({ start: "2027-03-10T14:15", end: "2027-03-10T15:45" });
    expect(moveStart(span, "2027-03-12T09:00")).toEqual({ start: "2027-03-12T09:00", end: "2027-03-12T10:30" });
  });

  test("carries over midnight", () => {
    expect(moveStart({ start: "2027-03-10T20:00", end: "2027-03-10T22:00" }, "2027-03-10T23:00").end).toBe("2027-03-11T01:00");
  });

  test("a night keeps its times when it moves onto the clock change", () => {
    const night = { start: "2027-03-20T23:00", end: "2027-03-21T07:00" };
    expect(moveStart(night, "2027-03-27T23:00")).toEqual({ start: "2027-03-27T23:00", end: "2027-03-28T07:00" });
  });
});

test("endAt: a time before the start is on the next day", () => {
  expect(endAt("2027-03-10T22:00", "23:30")).toBe("2027-03-10T23:30");
  expect(endAt("2027-03-10T22:00", "01:00")).toBe("2027-03-11T01:00");
  expect(endAt("2027-03-10T22:00", "22:00")).toBe("2027-03-11T22:00");
});

test("momentOf and minutesBetween", () => {
  expect(momentOf("2027-12-31", 1500)).toBe("2028-01-01T01:00");
  expect(minutesBetween("2027-03-10T09:00", "2027-03-10T10:30")).toBe(90);
});

test("timeChoices: the whole day, or what follows a start with its length", () => {
  expect(timeChoices()).toHaveLength(96);
  const after = timeChoices("23:30");
  expect(after.slice(0, 3)).toEqual([
    { time: "23:45", length: 15 },
    { time: "00:00", length: 30 },
    { time: "00:15", length: 45 },
  ]);
  expect(after.at(-1)).toEqual({ time: "23:15", length: 1425 });
});
