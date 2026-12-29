import { test, expect } from "vitest";
import { presets, taskFromMail } from "./actions";

test("task draft keeps only a clean title and a provider link", () => {
  const row = {source:"imap" as const, id:"a?x", title:"Topic\n\u202e", sender:"private", at:0, unread:true};
  expect(taskFromMail(row,"<x@y>")).toEqual({title:"Topic",notes:"mid:x@y"});
  expect(taskFromMail(row,"<x@y>\nhttp://bad").notes).toBe("");
  expect(taskFromMail(row,"<x@y@z>").notes).toBe("");
  expect(taskFromMail(row,"<x/y@host.test>").notes).toBe("mid:x%2Fy@host.test");
  expect(taskFromMail({...row,source:"outlook"},"").notes).toMatch(/read\/a%3Fx$/);
});
test("next Monday is in the future and local morning survives a clock change", () => {
  const d = presets(new Date(2026,2,23,20));
  expect(d.monday).toEqual(new Date(2026,2,30,9));
  expect(d.tomorrow).toEqual(new Date(2026,2,24,9));
});
