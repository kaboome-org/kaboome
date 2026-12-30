import { describe, expect, test } from "vitest";
import { cycleAlso, newInvitation, newPlaintextTargets, normalizeAlso, plaintextTargets } from "./also";

describe("further calendars of an event", () => {
  test("are canonical: one each, not the home calendar, the private choice wins", () => {
    const also = [
      { account: "work", details: true },
      { account: "private", details: true },
      { account: "acme", details: true },
      { account: "work", details: false },
    ];
    expect(normalizeAlso(also, "private")).toEqual([
      { account: "acme", details: true },
      { account: "work", details: false },
    ]);
  });

  test("plaintext goes where details are chosen, and home only when released", () => {
    const e = { account: "private", encrypt: true, also: [{ account: "work", details: true }, { account: "acme", details: false }] };
    expect(plaintextTargets(e)).toEqual(["work"]);
    expect(plaintextTargets({ ...e, encrypt: false })).toEqual(["private", "work"]);
  });

  test("only calendars that get plaintext for the first time need a confirmation", () => {
    const before = { account: "private", encrypt: true, also: [{ account: "work", details: true }] };
    expect(newPlaintextTargets(null, before)).toEqual(["work"]);
    expect(newPlaintextTargets(before, before)).toEqual([]);
    const more = { ...before, also: [...before.also, { account: "acme", details: true }] };
    expect(newPlaintextTargets(before, more)).toEqual(["acme"]);
    expect(newPlaintextTargets(more, before)).toEqual([]);
  });

  test("a calendar confirmed only on another device is asked about again", () => {
    const e = { account: "private", encrypt: true, also: [{ account: "work", details: true }], unconfirmed: ["work"] };
    expect(newPlaintextTargets(e, e)).toEqual(["work"]);
    expect(newPlaintextTargets(e, { ...e, also: [] })).toEqual([]);
  });

  test("a chip cycles off → busy → details → off", () => {
    let also = cycleAlso([], "work");
    expect(also).toEqual([{ account: "work", details: false }]);
    also = cycleAlso(also, "work");
    expect(also).toEqual([{ account: "work", details: true }]);
    expect(cycleAlso(also, "work")).toEqual([]);
  });

  test("a native invitation exposes the home calendar", () => {
    const e = { account: "private", encrypt: true, also: [], invite: "neutral" as const };
    expect(plaintextTargets(e)).toEqual(["private"]);
    expect(newPlaintextTargets({ ...e, invite: "private" }, e)).toEqual(["private"]);
    expect(newPlaintextTargets(e, { ...e, invite: "open" })).toEqual(["private"]);
    expect(newPlaintextTargets({ ...e, invite: "open" }, e)).toEqual([]);
  });

  test("a new guest of a native invitation needs the confirmation", () => {
    const guest = (address: string) => ({ address, name: "", status: "", resource: false, optional: false });
    const e = { account: "private", encrypt: true, also: [], invite: "open" as const, attendees: [guest("mailto:kim@x.org")] };
    const more = { ...e, attendees: [...e.attendees, guest("mailto:lou@y.de")] };
    expect(newPlaintextTargets(e, more)).toEqual(["private"]);
    expect(newInvitation(e, more)).toBe(true);
    expect(newPlaintextTargets(more, e)).toEqual([]);
    expect(newPlaintextTargets(e, { ...e, attendees: [guest("Kim@X.org")] })).toEqual([]);
    // Nobody is told about guests of a private event.
    expect(newPlaintextTargets({ ...e, invite: "private" }, { ...more, invite: "private" })).toEqual([]);
    // From another calendar the guests get a new invitation.
    expect(newInvitation(e, { ...e, account: "work" })).toBe(true);
  });
});
