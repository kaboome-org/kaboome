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
export function plaintextTargets(e: Pick<EventDto, "account" | "encrypt" | "also" | "invite">): string[] {
  // A native invitation is readable for the home calendar's provider too.
  const out = e.encrypt && (e.invite ?? "private") === "private" ? [] : [e.account];
  for (const a of normalizeAlso(e.also ?? [], e.account)) if (a.details) out.push(a.account);
  return out;
}

type Exposure = Pick<EventDto, "account" | "encrypt" | "also" | "invite" | "attendees" | "unconfirmed">;

/** Whether the provider would invite someone who was not a guest before. */
export function invitesMore(before: Exposure, after: Exposure): boolean {
  if ((after.invite ?? "private") === "private") return false;
  const address = (a: { address: string }) => a.address.trim().toLowerCase().replace(/^mailto:/, "");
  const had = new Set((before.attendees ?? []).map(address));
  return (after.attendees ?? []).some((a) => !had.has(address(a)));
}

/** The provider sends an invitation that shows more, reaches someone new or comes
 *  from another calendar than before: the confirmation says what guests see. */
export function newInvitation(before: Exposure | null, after: Exposure): boolean {
  if ((after.invite ?? "private") === "private") return false;
  return (
    !before || before.account !== after.account || revealed(after.invite) > revealed(before.invite) || invitesMore(before, after)
  );
}

/** Calendars that would get plaintext from saving `after` and did not before:
 *  these need an explicit confirmation naming what the provider sees. */
export function newPlaintextTargets(before: Exposure | null, after: Exposure): string[] {
  // Confirmed on another device, for another calendar: this one shows "Blocked" so far.
  const had = before ? plaintextTargets(before).filter((a) => !before.unconfirmed?.includes(a)) : [];
  const out = plaintextTargets(after).filter((a) => !had.includes(a));
  // Same calendar, but an invitation that shows more (neutral → open …) or has new guests.
  if (newInvitation(before, after) && !out.includes(after.account)) out.unshift(after.account);
  return out;
}

/** How much an invitation shows the provider and the guests. */
export function revealed(mode: EventDto["invite"]): number {
  return { private: 0, neutral: 1, open: 2, "open-details": 3 }[mode ?? "private"];
}

/** Toggles a further calendar: off → busy → details → off. */
export function cycleAlso(also: AlsoDto[], account: string): AlsoDto[] {
  const cur = also.find((a) => a.account === account);
  const rest = also.filter((a) => a.account !== account);
  if (!cur) return [...rest, { account, details: false }];
  if (!cur.details) return [...rest, { account, details: true }];
  return rest;
}
