// The Kaboome calendars ("accounts") as the last status reported them, shared by
// the side bar, the editors and the calendar views. `private` is always there.
import type { AccountInfo } from "./api";
import { t } from "./i18n/index.svelte";

let list = $state<AccountInfo[]>([]);

export const accounts = {
  get list(): AccountInfo[] {
    return list;
  },
  set(next: AccountInfo[]) {
    if (JSON.stringify(next) !== JSON.stringify(list)) list = next;
  },
};

/** Display name: the given one, "Personal"/"Privat" for the private calendar, else the id. */
export function accountLabel(id: string): string {
  if (id === "private") return t("account.private");
  if (id === STATES) return t("side.states");
  return list.find((a) => a.account === id)?.name || id;
}

/** "Work: Projects (Google, kim@example.org)": the calendar, and which one at the provider
 *  this device uses for it. Another device may use a different one, so a confirmation
 *  has to name it. Without a name it is the default one of that login, so a chosen
 *  calendar is named even if it is called like the label. */
export function accountWithProvider(id: string): string {
  const a = list.find((a) => a.account === id);
  const label = accountLabel(id);
  if (!a?.provider) return label;
  const name = a.email && a.calendar ? `${label}: ${a.calendar}` : label;
  const provider = t(a.provider === "outlook" ? "side.outlook" : "side.google");
  return `${name} (${a.email ? `${provider}, ${a.email}` : provider})`;
}

/** Colour slots (app.css `--cal-0` … `--cal-7`). Stable per id: private and work
 *  keep their old blue and green, others are hashed, so adding one moves none. */
const SLOTS = 8;
export function accountSlot(id: string): number {
  if (id === "private") return 0;
  if (id === "work") return 1;
  let h = 0;
  // Code points, not UTF-16 units: Rust hashes `char`s (habits.rs `account_color`).
  for (const c of id) h = (h * 31 + c.codePointAt(0)!) >>> 0;
  return 2 + (h % (SLOTS - 2));
}

/** The calendar of states (sick, away, kids at home …); not an account. */
export const STATES = "states";

/** Inline style that sets `--acc` to the account's colour. */
export function accountStyle(id: string): string {
  if (id === STATES) return "--acc: var(--cal-state)";
  return `--acc: var(--cal-${accountSlot(id)})`;
}
