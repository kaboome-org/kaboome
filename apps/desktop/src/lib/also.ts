// "Also in calendar …": the further calendars an event shows in (busy, or with
// details as a plaintext copy). Pure helpers for the event editor.
import type { AlsoDto, EventDto } from "./api";

/** The entries in canonical form: one per calendar, never the home calendar, sorted. */
export function normalizeAlso(also: AlsoDto[], home: string): AlsoDto[] {
  const byAccount = new Map<string, AlsoDto>();
  for (const a of also) {
    if (a.account === home) continue;
    const seen = byAccount.get(a.account);
    // Both choices for one calendar: the more private one wins (as in the core).
    byAccount.set(a.account, { account: a.account, details: (seen?.details ?? true) && a.details });
  }
  return [...byAccount.values()].sort((x, y) => x.account.localeCompare(y.account));
}

/** The calendars that get title, location and notes in plain text. */
export function plaintextTargets(e: Pick<EventDto, "account" | "encrypt" | "also">): string[] {
  const out = e.encrypt ? [] : [e.account];
  for (const a of normalizeAlso(e.also ?? [], e.account)) if (a.details) out.push(a.account);
  return out;
}

/** Calendars that would get plaintext from saving `after` and did not before:
 *  these need an explicit confirmation naming what the provider sees. */
export function newPlaintextTargets(
  before: Pick<EventDto, "account" | "encrypt" | "also"> | null,
  after: Pick<EventDto, "account" | "encrypt" | "also">,
): string[] {
  const had = before ? plaintextTargets(before) : [];
  return plaintextTargets(after).filter((a) => !had.includes(a));
}

/** Toggles a further calendar: off → busy → details → off. */
export function cycleAlso(also: AlsoDto[], account: string): AlsoDto[] {
  const cur = also.find((a) => a.account === account);
  const rest = also.filter((a) => a.account !== account);
  if (!cur) return [...rest, { account, details: false }];
  if (!cur.details) return [...rest, { account, details: true }];
  return rest;
}
