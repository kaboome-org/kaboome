import { describe, expect, test } from "vitest";
import { emptyTask, type TaskDto } from "./api";
import { groupByCategory, groupByDay, mostDays, prioLabel } from "./tasks";

const task = (uid: string, x: Partial<TaskDto> = {}): TaskDto => ({ ...emptyTask(), uid, work_uid: uid, title: uid, ...x });
const now = new Date(2027, 2, 10, 13);
const uids = (groups: { key: string; tasks: TaskDto[] }[]) => groups.map((g) => [g.key, g.tasks.map((t) => t.work_uid)]);

describe("groupByDay", () => {
  test("keeps what is left from earlier days and what is running under today", () => {
    const groups = groupByDay(
      [
        task("old", { day: "2027-03-08" }),
        task("now", { day: "2027-03-10" }),
        task("next", { day: "2027-03-11" }),
        task("running", { day: "2027-03-20", running_since: now.toISOString() }),
        task("none"),
      ],
      now,
    );
    expect(uids(groups)).toEqual([
      ["today", ["old", "now", "running"]],
      ["tomorrow", ["next"]],
      ["later", ["none"]],
    ]);
  });

  test("later: committed ones by day, then the rest in their order", () => {
    const groups = groupByDay([task("b"), task("far", { day: "2027-04-01" }), task("a"), task("near", { day: "2027-03-12" })], now);
    expect(uids(groups)[2]).toEqual(["later", ["near", "far", "b", "a"]]);
  });

  test("dropping on today or tomorrow means that day, on later none", () => {
    const [today, tomorrow, later] = groupByDay([], now);
    expect(today.day).toEqual(new Date(2027, 2, 10));
    expect(tomorrow.day).toEqual(new Date(2027, 2, 11));
    expect(later.day).toBeNull();
  });
});

describe("groupByCategory", () => {
  test("own categories by name, then without one, then groups of people", () => {
    const groups = groupByCategory([task("x"), task("w", { category: "Work" }), task("f", { group: true, account: "family" }), task("h", { category: "Home" })]);
    expect(groups.map((g) => [g.key, g.group])).toEqual([
      ["cat:Home", false],
      ["cat:Work", false],
      ["cat:", false],
      ["group:family", true],
    ]);
  });

  test("lists a routine once, with its first open occurrence", () => {
    const groups = groupByCategory([task("r", { work_uid: "r~1", repeat: "FREQ=DAILY" }), task("r", { work_uid: "r~2", repeat: "FREQ=DAILY" })]);
    expect(uids(groups)).toEqual([["cat:", ["r~1"]]]);
  });
});

test("prioLabel follows the iCalendar scale", () => {
  expect([0, 1, 2, 3, 5, 9].map(prioLabel)).toEqual(["", "P1", "P1", "P2", "P3", "P4"]);
});

describe("mostDays", () => {
  // The same cases as `a_goal_is_less_than_the_rule_asks_for` in goal.rs.
  test("is how many days of a week a rule has", () => {
    expect(mostDays("FREQ=DAILY")).toBe(7);
    expect(mostDays("FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR")).toBe(5);
    expect(mostDays("FREQ=WEEKLY;BYDAY=SA")).toBe(1);
    expect(mostDays("FREQ=WEEKLY")).toBe(1);
    expect(mostDays("FREQ=DAILY;INTERVAL=2")).toBe(4);
    expect(mostDays("FREQ=DAILY;INTERVAL=3")).toBe(3);
    expect(mostDays("FREQ=DAILY;INTERVAL=30")).toBe(1);
    expect(mostDays("FREQ=MONTHLY")).toBe(1);
    expect(mostDays("FREQ=YEARLY")).toBe(1);
    expect(mostDays(null)).toBe(0);
  });
});
