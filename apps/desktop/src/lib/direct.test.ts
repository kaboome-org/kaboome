import { describe, expect, test } from "vitest";
import { newPlaintextTargets, normalizeAlso } from "./also";
import { canWriteDirectly, changed, stopWriting, unconnected, writeDirectly, writesDirectly } from "./direct";

const guest = (email: string) => ({ address: `mailto:${email}`, name: "", status: "", resource: false, optional: false });
const [kim, lou, sam] = [guest("Kim@x.org"), guest("lou@y.org"), guest("sam@z.org")];
const accounts = [
  { account: "private", group: false, person: "me@x.org" },
  { account: "work", group: false, person: null },
  { account: "kim", group: false, person: "kim@x.org" },
  { account: "lou", group: false, person: "lou@y.org" },
  { account: "family", group: true, person: "sam@z.org" },
];
const draft = (...attendees: ReturnType<typeof guest>[]) => ({
  account: "private",
  encrypt: true,
  also: [{ account: "work", details: false }],
  invite: "private" as "private" | "open",
  attendees,
});

describe("writing into the guests' calendars", () => {
  test("is offered only when every guest's calendar is connected, and never chosen by itself", () => {
    expect(canWriteDirectly(draft(), accounts)).toBe(false);
    expect(canWriteDirectly(draft(kim, lou), accounts)).toBe(true);
    expect(canWriteDirectly(draft(kim, sam), accounts)).toBe(false);
    expect(unconnected(draft(kim, sam), accounts)).toEqual([sam]);
    const e = changed(draft(kim), { attendees: [kim, lou] }, accounts);
    expect(e.also).toEqual([{ account: "work", details: false }]);
    expect(writesDirectly(e, accounts)).toBe(false);
  });

  test("shows it in exactly their calendars, needs the confirmation, and invites nobody", () => {
    const before = { ...draft(kim, lou), invite: "open" as const };
    const e = { ...before, ...writeDirectly(before, accounts) };
    expect(writesDirectly(e, accounts)).toBe(true);
    expect(e.invite).toBe("private");
    expect(e.encrypt).toBe(true);
    expect(normalizeAlso(e.also, e.account)).toEqual([
      { account: "kim", details: true },
      { account: "lou", details: true },
      { account: "work", details: false },
    ]);
    expect(newPlaintextTargets(draft(kim, lou), e)).toEqual(["kim", "lou"]);
  });

  test("follows the guests, and ends when one of them is not connected", () => {
    let e = { ...draft(kim), ...writeDirectly(draft(kim), accounts) };
    e = changed(e, { attendees: [kim, lou] }, accounts);
    expect(writesDirectly(e, accounts)).toBe(true);
    e = changed(e, { attendees: [lou] }, accounts);
    expect(e.also).toEqual([{ account: "work", details: false }, { account: "lou", details: true }]);
    e = changed(e, { attendees: [lou, sam] }, accounts);
    expect(e.also).toEqual([{ account: "work", details: false }]);
    expect(e.invite).toBe("private");
    // Nor does the event stay readable for someone who is no guest any more.
    const alone = { ...draft(kim), ...writeDirectly(draft(kim), accounts) };
    expect(changed(alone, { attendees: [] }, accounts).also).toEqual([{ account: "work", details: false }]);
  });

  test("moving the event into a guest's calendar or a group keeps it consistent", () => {
    let e = { ...draft(kim, lou), ...writeDirectly(draft(kim, lou), accounts) };
    e = changed(e, { account: "kim" }, accounts);
    expect(e.encrypt).toBe(false);
    expect(normalizeAlso(e.also, e.account)).toEqual([{ account: "lou", details: true }, { account: "work", details: false }]);
    e = changed(e, { account: "private" }, accounts);
    expect(e.encrypt).toBe(true);
    expect(writesDirectly(e, accounts)).toBe(true);
    e = changed(e, { account: "family" }, accounts);
    expect(e.encrypt).toBe(true);
    expect(e.also.some((a) => a.details)).toBe(false);
  });

  test("an invitation instead takes the copies out, so nobody has it twice", () => {
    const e = { ...draft(kim), ...writeDirectly(draft(kim), accounts) };
    expect(stopWriting(e, accounts).also).toEqual([{ account: "work", details: false }]);
    // A choice of the user that has nothing to do with the guests stays.
    const own = { ...e, also: [{ account: "work", details: true }, { account: "kim", details: true }] };
    expect(stopWriting(own, accounts).also).toEqual([{ account: "work", details: true }]);
    expect(stopWriting({ ...draft(kim), encrypt: false }, accounts).encrypt).toBe(false);
  });
});
