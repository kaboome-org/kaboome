import type { CalItem } from "../api";

type Occupancy = Pick<CalItem, "start" | "end" | "busy" | "kind" | "status">;

/** Up to two choices per weekday. Iterate civil dates across offset changes. */
export function freeSlots(now: Date, items: Occupancy[]) {
  const events = items.filter(e => e.busy || (e.kind === "block" && e.status !== "missed"))
    .map(e => [Date.parse(e.start), Date.parse(e.end)]);
  const slots: Date[] = [];
  for (let day = 0; day < 7; day++) {
    const start = new Date(now.getFullYear(), now.getMonth(), now.getDate() + day, 9);
    if (start.getDay() === 0 || start.getDay() === 6) continue;
    let count = 0;
    for (; start.getHours() < 17 && count < 2; start.setMinutes(start.getMinutes() + 30)) {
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
