// The guest list of an event: pure helpers for the people picker.
import type { Attendee, Person } from "./api";

/** `mailto:Kim@X.org` → `kim@x.org`. */
export function emailOf(address: string): string {
  return address.trim().replace(/^mailto:/i, "").toLowerCase();
}

/** Adds a suggestion to the list, unless that address is already on it. */
export function addGuest(list: Attendee[], p: Person): Attendee[] {
  if (list.some((a) => emailOf(a.address) === p.email)) return list;
  return [...list, { address: `mailto:${p.email}`, name: p.name, status: "", resource: false, optional: false }];
}

export function removeGuest(list: Attendee[], email: string): Attendee[] {
  return list.filter((a) => emailOf(a.address) !== email);
}

/** Display name: the name, else the address. */
export function guestLabel(a: Attendee): string {
  return a.name || emailOf(a.address);
}
