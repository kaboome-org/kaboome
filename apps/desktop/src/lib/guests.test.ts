import { describe, expect, test } from "vitest";
import { addGuest, emailOf, guestLabel, removeGuest } from "./guests";
import type { Person } from "./api";

const kim: Person = { email: "kim@x.org", name: "Kim", source: "calendar", kaboome: false };

describe("guest list", () => {
  test("adds each address once and removes by address", () => {
    let list = addGuest([], kim);
    expect(list).toEqual([{ address: "mailto:kim@x.org", name: "Kim", status: "", resource: false, optional: false }]);
    expect(addGuest([{ ...list[0], address: "mailto:KIM@x.org" }], kim)).toHaveLength(1);
    list = removeGuest(list, "kim@x.org");
    expect(list).toEqual([]);
  });

  test("shows the name, else the address", () => {
    expect(emailOf("MAILTO:Kim@X.org")).toBe("kim@x.org");
    expect(guestLabel({ address: "mailto:lou@y.de", name: "", status: "", resource: false, optional: false })).toBe("lou@y.de");
  });
});
