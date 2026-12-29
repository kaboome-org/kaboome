// Guests whose calendars are connected here: the event is written straight into
// their calendars (a copy with details, see also.ts) instead of being sent as an
// invitation. Pure helpers for the event editor.
import type { AccountInfo, Attendee, EventDto } from "./api";
import { plaintextTargets } from "./also";
import { emailOf } from "./guests";

type Known = Pick<AccountInfo, "account" | "group" | "person">;
export type Shown = Pick<EventDto, "account" | "encrypt"> & Required<Pick<EventDto, "also" | "invite">>;
type Draft = Shown & { attendees: Attendee[] };

/** The guest's calendar, if connected here (the event's own calendar first). */
export function calendarOf(guest: Attendee, accounts: Known[], home: string): string | null {
  const email = emailOf(guest.address);
  const theirs = accounts.filter((a) => !a.group && a.person === email).map((a) => a.account);
  return theirs.includes(home) ? home : (theirs[0] ?? null);
}

function calendarsOf(e: Draft, accounts: Known[]): string[] {
  return e.attendees.map((g) => calendarOf(g, accounts, e.account)).filter((a) => a !== null);
}

/** Guests without a connected calendar: with any of them, only an invitation reaches everyone. */
export function unconnected(e: Draft, accounts: Known[]): Attendee[] {
  return e.attendees.filter((g) => calendarOf(g, accounts, e.account) === null);
}

/** Whether every guest's calendar is connected, so the event can be written into them. */
export function canWriteDirectly(e: Draft, accounts: Known[]): boolean {
  return e.attendees.length > 0 && unconnected(e, accounts).length === 0;
}

/** Whether the event is written into every guest's calendar (and nobody is mailed). */
export function writesDirectly(e: Draft, accounts: Known[]): boolean {
  if (e.invite !== "private" || !canWriteDirectly(e, accounts)) return false;
  const readable = plaintextTargets(e);
  return calendarsOf(e, accounts).every((a) => readable.includes(a));
}

/** Writes the event into every guest's calendar, with details. */
export function writeDirectly(e: Draft, accounts: Known[]): Shown {
  const theirs = calendarsOf(e, accounts);
  const others = [...new Set(theirs)].filter((a) => a !== e.account);
  return {
    account: e.account,
    encrypt: e.encrypt && !theirs.includes(e.account),
    also: [...e.also.filter((x) => !others.includes(x.account)), ...others.map((account) => ({ account, details: true }))],
    invite: "private",
  };
}

/** Takes the copies out of the guests' calendars again: an invitation would show the
 *  event there twice, and "nobody notified" means nothing reaches them. */
export function stopWriting(e: Draft, accounts: Known[]): Shown {
  const theirs = calendarsOf(e, accounts);
  return {
    account: e.account,
    encrypt: e.encrypt || (writesDirectly(e, accounts) && theirs.includes(e.account)),
    also: e.also.filter((x) => !x.details || !theirs.includes(x.account)),
    invite: e.invite,
  };
}

/** Other guests, or another calendar for the event: if it was written into the guests'
 *  calendars, that follows as long as all of them are connected. Otherwise it ends
 *  there; it never turns into an e-mail by itself. */
export function changed(e: Draft, next: Partial<Pick<Draft, "attendees" | "account">>, accounts: Known[]): Draft {
  if (!writesDirectly(e, accounts)) return { ...e, ...next };
  const after = { ...e, ...stopWriting(e, accounts), ...next };
  const toGroup = accounts.some((a) => a.account === after.account && a.group);
  return canWriteDirectly(after, accounts) && !toGroup ? { ...after, ...writeDirectly(after, accounts) } : after;
}
