import type { CalItem } from "../api";

type Occupancy = Pick<CalItem, "start" | "end" | "busy" | "kind" | "status">;

export interface Availability { days: number[]; from: string; to: string }
function minutes(clock: string) {
  const [hours, mins] = clock.split(":").map(Number);
  return hours * 60 + mins;
}

/** Up to two choices per selected day. Iterate civil dates across offset changes. */
export function freeSlots(now: Date, items: Occupancy[], hours: Availability) {
  const from = minutes(hours.from), end = minutes(hours.to);
  if (!(from >= 0 && from < 1440 && end >= 0 && end <= 1440 && end !== from)) return [];
  // Hours that cross midnight end on the next day and count to the day they began.
  const to = end < from ? end + 1440 : end;
  const events = items.filter(e => e.busy || (e.kind === "block" && e.status !== "missed"))
    .map(e => [Date.parse(e.start), Date.parse(e.end)]);
  const slots: Date[] = [];
  // Last night's hours may still go on.
  for (let day = end < from ? -1 : 0; day < 7; day++) {
    const date = new Date(now.getFullYear(), now.getMonth(), now.getDate() + day);
    if (!hours.days.includes((date.getDay()+6)%7)) continue;
    let count = 0;
    for (let m = from; m + 30 <= to && count < 2; m += 30) {
      const start = new Date(date);
      start.setHours(0,m,0,0);
      // Skip nonexistent civil times and slots straddling a clock change.
      if (start.getHours()*60+start.getMinutes() !== m % 1440 ||
          start.getTimezoneOffset() !== new Date(+start+1800000).getTimezoneOffset()) continue;
      const ms = start.getTime();
      if (ms <= +now || events.some(([a,b]) => a < ms + 1800000 && b > ms)) continue;
      slots.push(new Date(start));
      count++;
    }
  }
  return slots;
}

export function slotText(start: Date, locale: string) {
  const end = new Date(+start + 1800000);
  return start.toLocaleString(locale, {dateStyle:"medium", timeStyle:"short"}) + " – " +
    end.toLocaleTimeString(locale, {hour:"numeric", minute:"2-digit", timeZoneName:"short"});
}
