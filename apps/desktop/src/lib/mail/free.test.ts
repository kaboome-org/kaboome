import { test, expect } from "vitest";
import { freeSlots, slotText } from "./free";

test("free time respects overlaps, blocks, local weekdays and the end boundary", () => {
  const now = new Date(2026, 2, 27, 16, 45);
  const at = (m: number) => new Date(2026, 2, 30, 9, m).toISOString();
  const slots = freeSlots(now, [
    {start:at(-5),end:at(15),busy:true,kind:"event",status:""},
    {start:at(30),end:at(60),busy:false,kind:"block",status:"planned"},
    {start:at(60),end:at(120),busy:false,kind:"event",status:""},
  ], {days:[0,1,2,3,4], from:"09:00", to:"17:00"});
  expect(slots[0].toISOString()).toBe(at(60));
  expect(slots[1].toISOString()).toBe(at(90));
  expect(slots.every(s => s > now && s.getDay() > 0 && s.getDay() < 6)).toBe(true);
  expect(slotText(slots[0], "de")).toContain("10:30");
});

test("evening availability on Saturday is honored without weekday defaults", () => {
  const now = new Date(2026, 2, 27, 21);
  const hours = {days:[5], from:"19:15", to:"20:14"};
  expect(freeSlots(now, [], hours)).toEqual([new Date(2026,2,28,19,15)]);
  expect(freeSlots(now, [], {...hours,days:[]})).toEqual([]);
  expect(freeSlots(now, [], {...hours,from:""})).toEqual([]);
});

test("a night shift offers times after midnight, also of the night that has begun", () => {
  // Friday night, one o'clock on Saturday; hours of Friday only.
  const hours = {days:[4], from:"22:00", to:"06:00"};
  expect(freeSlots(new Date(2026, 2, 21, 1), [], hours).slice(0,2)).toEqual([new Date(2026,2,21,1,30), new Date(2026,2,21,2)]);
  const busy = [{start:new Date(2026,2,20,22).toISOString(), end:new Date(2026,2,21,0,30).toISOString(), busy:true, kind:"event" as const, status:"" as const}];
  expect(freeSlots(new Date(2026, 2, 20, 12), busy, hours)).toEqual([new Date(2026,2,21,0,30), new Date(2026,2,21,1)]);
  expect(freeSlots(new Date(2026, 2, 21, 7), [], hours)[0]).toEqual(new Date(2026,2,27,22));
  expect(freeSlots(new Date(2026, 2, 20, 12), [], {...hours, to:"22:00"})).toEqual([]);
});
