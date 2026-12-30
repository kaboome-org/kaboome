// Account names and colours. The colour slot must match `account_color` in
// src-tauri/src/habits.rs, which colours the same accounts on Android widgets
// and notifications.
import { afterEach, describe, expect, test } from "vitest";
import type { AccountInfo } from "./api";
import { STATES, accountLabel, accountSlot, accountStyle, accountWithProvider, accounts } from "./accounts.svelte";
import { i18n } from "./i18n/index.svelte";

afterEach(() => {
  accounts.set([]);
  i18n.set("en");
});

/** `account_color`'s slot rule from habits.rs, written out the way Rust runs
 *  it: over Unicode scalar values (`c as u32`), wrapping at 2^32. */
function rustSlot(id: string): number {
  if (id === "private") return 0;
  if (id === "work") return 1;
  let h = 0n;
  for (const c of id) h = (h * 31n + BigInt(c.codePointAt(0)!)) % 2n ** 32n;
  return 2 + Number(h % 6n);
}

const info = (account: string, name: string): AccountInfo => ({
  account,
  name,
  provider: "google",
  private: account === "private",
  email: null,
  calendar: null,
  needs_calendar: false,
  bound: true,
  expired: false,
  group: false,
  contacts: false,
});

describe("accountSlot", () => {
  test("private and work keep their fixed slots", () => {
    expect(accountSlot("private")).toBe(0);
    expect(accountSlot("work")).toBe(1);
  });

  test("other ids are hashed into the slots 2 to 7", () => {
    // Values computed independently with the Rust rule.
    expect(accountSlot("family")).toBe(2);
    expect(accountSlot("a")).toBe(3);
    expect(accountSlot("team")).toBe(5);
    expect(accountSlot("Work")).toBe(7);
  });

  test("never hands out the slots of private and work to other ids", () => {
    for (let i = 0; i < 500; i++) {
      const slot = accountSlot(`acc-${i}`);
      expect(slot).toBeGreaterThanOrEqual(2);
      expect(slot).toBeLessThanOrEqual(7);
    }
  });

  test("matches the Rust rule for long ids, where the hash wraps around", () => {
    const long = "x".repeat(200);
    expect(accountSlot(long)).toBe(6);
    expect(accountSlot(long)).toBe(rustSlot(long));
  });

  test("matches the Rust rule for ids with letters outside ASCII", () => {
    for (const id of ["büro", "família", "日本", "Ωmega"]) expect(accountSlot(id), id).toBe(rustSlot(id));
    expect(accountSlot("büro")).toBe(7);
  });

  test("matches the Rust rule for ids with characters outside the BMP, such as emoji", () => {
    for (const id of ["🎉 party", "𝔣amily", "a😀b"]) expect(accountSlot(id), id).toBe(rustSlot(id));
    expect(accountSlot("🎉 party")).toBe(5);
  });

  test("matches the Rust rule for many generated ids", () => {
    for (let i = 0; i < 1000; i++) {
      const cp = 32 + ((i * 7919) % 0x2ffff);
      if (cp >= 0xd800 && cp <= 0xdfff) continue; // lone surrogates cannot be in a Rust string
      const id = `${String.fromCodePoint(cp)}cal${i}`;
      expect(accountSlot(id), id).toBe(rustSlot(id));
    }
  });

  test("is the same on every call", () => {
    expect(accountSlot("family")).toBe(accountSlot("family"));
  });
});

describe("accountStyle", () => {
  test("sets the account's colour slot", () => {
    expect(accountStyle("private")).toBe("--acc: var(--cal-0)");
    expect(accountStyle("team")).toBe("--acc: var(--cal-5)");
  });

  test("gives the calendar of states its own colour", () => {
    expect(accountStyle(STATES)).toBe("--acc: var(--cal-state)");
  });
});

describe("accountLabel", () => {
  test("names the private calendar in the UI language", () => {
    expect(accountLabel("private")).toBe("Personal");
    i18n.set("de");
    expect(accountLabel("private")).toBe("Privat");
  });

  test("names the calendar of states", () => {
    expect(accountLabel(STATES)).toBe("States");
  });

  test("uses the name the account was given", () => {
    accounts.set([info("private", "Mine"), info("team", "The Team")]);
    expect(accountLabel("team")).toBe("The Team");
    // The private calendar keeps its translated name.
    expect(accountLabel("private")).toBe("Personal");
  });

  test("falls back to the id for unknown accounts and empty names", () => {
    accounts.set([info("team", "")]);
    expect(accountLabel("team")).toBe("team");
    expect(accountLabel("gone")).toBe("gone");
  });
});

describe("accounts", () => {
  test("keeps the list it was given", () => {
    const list = [info("private", "")];
    accounts.set(list);
    expect(accounts.list).toEqual(list);
  });

  test("keeps the old list when an equal one arrives, so nothing re-renders", () => {
    const first = [info("private", "")];
    accounts.set(first);
    accounts.set([info("private", "")]);
    expect(accounts.list).toBe(first);
  });

  test("replaces the list when it changed", () => {
    accounts.set([info("private", "")]);
    const next = [info("private", ""), info("team", "Team")];
    accounts.set(next);
    expect(accounts.list).toBe(next);
  });
});

describe("accountWithProvider", () => {
  const work = { ...info("work", "Work"), email: "kim@example.org" };

  test("names the provider's calendar and the login, so two calendars never look the same", () => {
    accounts.set([{ ...work, calendar: "Projects" }]);
    expect(accountWithProvider("work")).toBe("Work: Projects (Google, kim@example.org)");
    accounts.set([{ ...work, calendar: "Team", provider: "outlook" }]);
    expect(accountWithProvider("work")).toBe("Work: Team (Outlook, kim@example.org)");
  });

  test("a chosen calendar called like the label differs from the default one of the login", () => {
    accounts.set([work]);
    expect(accountWithProvider("work")).toBe("Work (Google, kim@example.org)");
    accounts.set([{ ...work, calendar: "Work" }]);
    expect(accountWithProvider("work")).toBe("Work: Work (Google, kim@example.org)");
  });

  test("a device that is not signed in only knows the provider", () => {
    accounts.set([{ ...work, email: null, bound: false }]);
    expect(accountWithProvider("work")).toBe("Work (Google)");
    expect(accountWithProvider("gone")).toBe("gone");
  });
});
