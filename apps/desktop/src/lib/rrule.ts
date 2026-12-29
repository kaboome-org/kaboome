// Recurrence choices like Google Calendar: suggestions derived from the start
// date, plus a custom rule. Produces the RRULE subset the core expands
// (crates/kaboome-core/src/recur.rs).
import { i18n, t, tn } from "./i18n/index.svelte";

export type Freq = "DAILY" | "WEEKLY" | "MONTHLY" | "YEARLY";

/** The custom-rule form. Weekdays: 0 = Monday … 6 = Sunday. */
export interface RuleForm {
  freq: Freq;
  interval: number;
  /** WEEKLY: on these weekdays. */
  byDay: number[];
  /** MONTHLY: on the start's day of month, on its n-th weekday, or on its last one. */
  monthly: "day" | "nth" | "last";
  end: "never" | "until" | "count";
  /** yyyy-mm-dd, last day included */
  until: string;
  count: number;
}

export interface Suggestion {
  id: string;
  label: string;
  rrule: string;
}

const CODES = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];

/** 0 = Monday … 6 = Sunday */
export const weekdayIndex = (d: Date) => (d.getDay() + 6) % 7;

/** Which occurrence of its weekday in the month `d` is (1–5), and whether it is the last one. */
export function weekOfMonth(d: Date): { nth: number; last: boolean } {
  const nth = Math.ceil(d.getDate() / 7);
  const next = new Date(d.getFullYear(), d.getMonth(), d.getDate() + 7);
  return { nth, last: next.getMonth() !== d.getMonth() };
}

export function weekdayName(i: number, style: "long" | "narrow" | "short" = "long"): string {
  // 2024-01-01 was a Monday.
  return new Intl.DateTimeFormat(i18n.intl, { weekday: style }).format(new Date(2024, 0, 1 + i));
}

function ordinal(n: number, last: boolean): string {
  return t(last ? "rrule.last" : (["rrule.first", "rrule.second", "rrule.third", "rrule.fourth", "rrule.fifth"] as const)[n - 1]);
}

/** Canonical RRULE for a form, relative to the event's start. */
export function build(f: RuleForm, start: Date): string {
  const parts = [`FREQ=${f.freq}`];
  const interval = Math.floor(f.interval);
  if (interval > 1) parts.push(`INTERVAL=${interval}`);
  if (f.freq === "WEEKLY") {
    const days = f.byDay.length ? [...new Set(f.byDay)].sort() : [weekdayIndex(start)];
    parts.push(`BYDAY=${days.map((d) => CODES[d]).join(",")}`);
  }
  if (f.freq === "MONTHLY" && f.monthly !== "day") {
    const { nth } = weekOfMonth(start);
    parts.push(`BYDAY=${f.monthly === "last" ? -1 : nth}${CODES[weekdayIndex(start)]}`);
  }
  if (f.end === "count" && f.count >= 1) parts.push(`COUNT=${Math.floor(f.count)}`);
  if (f.end === "until" && f.until) parts.push(`UNTIL=${f.until.replaceAll("-", "")}`);
  return parts.join(";");
}

/** A form for an RRULE, or null for rules this editor cannot show. */
export function parse(rrule: string, start: Date): RuleForm | null {
  const f = defaultForm(start);
  // BYDAY is checked once FREQ is known (the parts may come in any order).
  let byDay: string | null = null;
  for (const part of rrule.replace(/^RRULE:/, "").split(";").filter(Boolean)) {
    const [k, v] = part.split("=");
    if (!v) return null;
    switch (k.toUpperCase()) {
      case "FREQ":
        if (!["DAILY", "WEEKLY", "MONTHLY", "YEARLY"].includes(v)) return null;
        f.freq = v as Freq;
        break;
      case "INTERVAL":
        f.interval = Number(v) || 1;
        break;
      case "COUNT":
        f.end = "count";
        f.count = Number(v) || 1;
        break;
      case "UNTIL":
        f.end = "until";
        f.until = `${v.slice(0, 4)}-${v.slice(4, 6)}-${v.slice(6, 8)}`;
        break;
      case "BYDAY":
        byDay = v;
        break;
      case "BYMONTHDAY":
        if (Number(v) !== start.getDate()) return null;
        f.monthly = "day";
        break;
      case "WKST":
        break;
      default:
        return null;
    }
  }
  if (byDay !== null && !readByDay(f, byDay, start)) return null;
  return f;
}

/** Puts BYDAY into the form; false if the editor would write another rule
 *  back: weekdays only in weekly rules, an n-th weekday only in monthly ones
 *  and only the start's own (the form keeps no other). */
function readByDay(f: RuleForm, v: string, start: Date): boolean {
  if (f.freq === "WEEKLY") {
    f.byDay = v.split(",").map((c) => CODES.indexOf(c));
    return f.byDay.length > 0 && !f.byDay.includes(-1);
  }
  const m = v.match(/^([+-]?\d)(MO|TU|WE|TH|FR|SA|SU)$/);
  if (f.freq !== "MONTHLY" || !m || CODES.indexOf(m[2]) !== weekdayIndex(start)) return false;
  const { nth, last } = weekOfMonth(start);
  if (m[1] === "-1" && last) f.monthly = "last";
  else if (Number(m[1]) === nth) f.monthly = "nth";
  else return false;
  return true;
}

export function defaultForm(start: Date): RuleForm {
  const until = new Date(start.getFullYear(), start.getMonth() + 3, start.getDate());
  const pad = (n: number) => String(n).padStart(2, "0");
  return {
    freq: "WEEKLY",
    interval: 1,
    byDay: [weekdayIndex(start)],
    monthly: "day",
    end: "never",
    until: `${until.getFullYear()}-${pad(until.getMonth() + 1)}-${pad(until.getDate())}`,
    count: 13,
  };
}

/** Google Calendar's suggestions for an event starting at `start`. */
export function suggestions(start: Date): Suggestion[] {
  const day = weekdayIndex(start);
  const { nth, last } = weekOfMonth(start);
  const dateText = new Intl.DateTimeFormat(i18n.intl, { month: "long", day: "numeric" }).format(start);
  const out: Suggestion[] = [
    { id: "daily", label: t("rrule.daily"), rrule: "FREQ=DAILY" },
    { id: "weekly", label: t("rrule.weeklyOn", { day: weekdayName(day) }), rrule: `FREQ=WEEKLY;BYDAY=${CODES[day]}` },
  ];
  if (nth <= 4) {
    out.push({
      id: "monthlyNth",
      label: t("rrule.monthlyOnNth", { nth: ordinal(nth, false), day: weekdayName(day) }),
      rrule: `FREQ=MONTHLY;BYDAY=${nth}${CODES[day]}`,
    });
  }
  if (last) {
    out.push({
      id: "monthlyLast",
      label: t("rrule.monthlyOnNth", { nth: ordinal(nth, true), day: weekdayName(day) }),
      rrule: `FREQ=MONTHLY;BYDAY=-1${CODES[day]}`,
    });
  }
  out.push(
    { id: "yearly", label: t("rrule.yearlyOn", { date: dateText }), rrule: "FREQ=YEARLY" },
    { id: "weekdays", label: t("rrule.weekdays"), rrule: "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR" },
  );
  return out;
}

/** The suggestion an RRULE is, if any (compared in canonical form). */
export function matchSuggestion(rrule: string, start: Date): string | null {
  const f = parse(rrule, start);
  if (!f) return null;
  const canonical = build(f, start);
  return suggestions(start).find((s) => s.rrule === canonical)?.id ?? null;
}

/** "Monthly on the first Tuesday" etc. for the custom form's monthly choices. */
export function monthlyLabel(kind: RuleForm["monthly"], start: Date): string {
  if (kind === "day") return t("rrule.monthlyOnDay", { day: start.getDate() });
  const { nth } = weekOfMonth(start);
  return t("rrule.monthlyOnNth", { nth: ordinal(nth, kind === "last"), day: weekdayName(weekdayIndex(start)) });
}

const list = (parts: string[]) => new Intl.ListFormat(i18n.intl, { type: "conjunction" }).format(parts);

/** A rule in words, from the form: "Every 2 weeks on Tue and Thu, 10 times". */
export function describeForm(f: RuleForm, start: Date): string {
  const n = Math.max(1, Math.floor(f.interval));
  const every = n === 1 ? t(`rrule.each.${f.freq}`) : t("rrule.everyN", { n, unit: tn(`rrule.unit.${f.freq}`, n) });
  let on = "";
  if (f.freq === "WEEKLY") {
    const days = f.byDay.length ? [...new Set(f.byDay)].sort() : [weekdayIndex(start)];
    on = list(days.map((d) => weekdayName(d, days.length > 2 ? "short" : "long")));
  } else if (f.freq === "MONTHLY") {
    const { nth } = weekOfMonth(start);
    on = f.monthly === "day" ? t("rrule.dayN", { day: start.getDate() }) : t("rrule.theNth", { nth: ordinal(nth, f.monthly === "last"), day: weekdayName(weekdayIndex(start)) });
  } else if (f.freq === "YEARLY") {
    on = new Intl.DateTimeFormat(i18n.intl, { month: "long", day: "numeric" }).format(start);
  }
  let text = on ? t("rrule.on", { every, on }) : every;
  if (f.end === "count") text += tn("rrule.times", Math.max(1, Math.floor(f.count)));
  if (f.end === "until" && f.until) {
    const [y, m, d] = f.until.split("-").map(Number);
    text += t("rrule.untilText", { date: new Intl.DateTimeFormat(i18n.intl, { dateStyle: "medium" }).format(new Date(y, m - 1, d)) });
  }
  return text;
}

/** A stored rule in words; one the form cannot show stays as it is. */
export function describeRule(rrule: string, start: Date): string {
  const f = parse(rrule, start);
  return f ? describeForm(f, start) : rrule;
}

/** The first `max` days the rule falls on, by the same steps as the core
 *  (`recur::occurrences`), for the preview in the editor. */
export function firstDays(f: RuleForm, start: Date, max: number): Date[] {
  const [y, m, d] = [start.getFullYear(), start.getMonth(), start.getDate()];
  const n = Math.max(1, Math.floor(f.interval));
  const limit = f.end === "count" ? Math.min(max, Math.max(1, Math.floor(f.count))) : max;
  const until = f.end === "until" && f.until ? f.until : null;
  const day0 = new Date(y, m, d);
  const out: Date[] = [];
  for (let step = 0; step < 400 && out.length < limit; step++) {
    let days: Date[];
    if (f.freq === "DAILY") days = [new Date(y, m, d + step * n)];
    else if (f.freq === "WEEKLY") {
      const byDay = f.byDay.length ? [...new Set(f.byDay)].sort() : [weekdayIndex(start)];
      days = byDay.map((w) => new Date(y, m, d - weekdayIndex(start) + step * n * 7 + w));
    } else if (f.freq === "YEARLY") {
      // 29 February falls on the 28th in other years.
      const last = new Date(y + step * n, m + 1, 0).getDate();
      days = [new Date(y + step * n, m, Math.min(d, last))];
    } else if (f.monthly === "day") {
      // Months without that day are skipped.
      const x = new Date(y, m + step * n, d);
      days = x.getDate() === d ? [x] : [];
    } else {
      const first = new Date(y, m + step * n, 1);
      const offset = (weekdayIndex(start) - weekdayIndex(first) + 7) % 7;
      const length = new Date(first.getFullYear(), first.getMonth() + 1, 0).getDate();
      const date = f.monthly === "last" ? 1 + offset + 7 * Math.floor((length - 1 - offset) / 7) : 1 + offset + 7 * (weekOfMonth(start).nth - 1);
      days = date <= length ? [new Date(first.getFullYear(), first.getMonth(), date)] : [];
    }
    for (const x of days) {
      if (x < day0) continue;
      const pad = (v: number) => String(v).padStart(2, "0");
      if (until && `${x.getFullYear()}-${pad(x.getMonth() + 1)}-${pad(x.getDate())}` > until) return out;
      if (out.length < limit) out.push(x);
    }
  }
  return out;
}
