// Finds day and time in what someone types: "Coffee tomorrow 11:00", "Zahnarzt
// Freitag 14 Uhr". Plain rules in English and German at the same time, no model
// and no network. The result is only offered; the user takes it over or not.
import { addDays, startOfDay } from "./dates";

export interface Recognized {
  /** What is left of the text without day and time. */
  title: string;
  /** Local midnight; null when no day was named. */
  day: Date | null;
  /** Minutes after midnight; null when no time was named. */
  start: number | null;
  /** Minutes after midnight, above `start` (over 1440: on the next day). */
  end: number | null;
}

const WEEKDAYS: Record<string, number> = {
  monday: 0, montag: 0, tuesday: 1, dienstag: 1, wednesday: 2, mittwoch: 2, thursday: 3, donnerstag: 3,
  friday: 4, freitag: 4, saturday: 5, samstag: 5, sonnabend: 5, sunday: 6, sonntag: 6,
};
const MONTHS = [
  ["january", "jan", "januar", "jänner"], ["february", "feb", "februar"], ["march", "mar", "märz"], ["april", "apr"], ["may", "mai"],
  ["june", "jun", "juni"], ["july", "jul", "juli"], ["august", "aug"], ["september", "sep", "sept"], ["october", "oct", "oktober", "okt"],
  ["november", "nov"], ["december", "dec", "dezember", "dez"],
];
const monthOf = (name: string) => MONTHS.findIndex((m) => m.includes(name.toLowerCase()));

// \b does not know umlauts: a word starts after a space (or the beginning) and ends before a space or sign.
// What stands before is captured, not looked behind at: Safari 16.0 cannot do that. `take` leaves it in the text.
const PRE = "(^|[\\s(])";
const POST = "(?=$|[\\s,;.!?)])";
const word = (body: string) => new RegExp(`${PRE}(?:${body})${POST}`, "iu");
const names = MONTHS.flat().sort((a, b) => b.length - a.length).join("|");
const weekdays = Object.keys(WEEKDAYS).join("|");

/** Tries the patterns in turn; cuts the first hit out of the text. */
type Rule<T> = [RegExp, (m: string[]) => T | null];
function take<T>(text: string, rules: Rule<T>[]): { value: T; rest: string } | null {
  for (const [re, read] of rules) {
    const m = text.match(re);
    if (!m) continue;
    const [all, before, ...groups] = m;
    const value = read([all, ...groups]);
    if (value !== null) return { value, rest: `${text.slice(0, m.index! + before.length)} ${text.slice(m.index! + all.length)}` };
  }
  return null;
}

/** A calendar day, or null for one that does not exist (31.2.). Without a year: the next such day. */
function dateOf(now: Date, month: number, day: number, year?: string): Date | null {
  const make = (y: number) => {
    const d = new Date(y, month, day);
    return d.getMonth() === month && d.getDate() === day ? d : null;
  };
  if (month < 0 || month > 11) return null;
  if (year) return make(year.length === 2 ? 2000 + Number(year) : Number(year));
  const d = make(now.getFullYear());
  return d && d < startOfDay(now) ? make(now.getFullYear() + 1) : (d ?? make(now.getFullYear() + 1));
}

function takeDay(text: string, now: Date) {
  const today = startOfDay(now);
  const on = "(?:(?:on|am|den|the)\\s+)?";
  return take<Date>(text, [
    [word("(?:day after tomorrow|übermorgen)"), () => addDays(today, 2)],
    // "heute morgen" and "this morning" are today, not tomorrow.
    [word("(?:heute(?:\\s+(?:morgen|früh|mittag|nachmittag|abend))?|today|tonight|this (?:morning|afternoon|evening))"), () => today],
    [word(`(?:(?:tomorrow)(?:\\s+(?:morning|afternoon|evening))?|morgen(?:\\s+(?:früh|mittag|nachmittag|abend))?)`), () => addDays(today, 1)],
    [word("in\\s+(\\d{1,3})\\s+(days?|tagen?|weeks?|wochen?)"), (m) => addDays(today, Number(m[1]) * (/^[dt]/i.test(m[2]) ? 1 : 7))],
    [word("(\\d{4})-(\\d{2})-(\\d{2})"), (m) => dateOf(now, Number(m[2]) - 1, Number(m[3]), m[1])],
    [word(`${on}(\\d{1,2})(?:\\.|st|nd|rd|th)?\\s*(?:of\\s+)?(${names})\\.?(?:\\s+(\\d{4}))?`), (m) => dateOf(now, monthOf(m[2]), Number(m[1]), m[3])],
    [word(`${on}(${names})\\.?\\s+(\\d{1,2})(?:st|nd|rd|th)?(?:,?\\s+(\\d{4}))?`), (m) => dateOf(now, monthOf(m[1]), Number(m[2]), m[3])],
    [new RegExp(`${PRE}${on}(\\d{1,2})\\.(\\d{1,2})\\.(\\d{4}|\\d{2})?(?=$|[\\s,;!?)])`, "iu"), (m) => dateOf(now, Number(m[2]) - 1, Number(m[1]), m[3])],
    [
      word(`(?:(?:on|am|this|next|diesen|nächsten|kommenden)\\s+)?(${weekdays})(?:\\s*(?:morning|afternoon|evening|früh|vormittag|mittag|nachmittag|abend))?`),
      // The coming one: on a Monday, "Monday" is in a week.
      (m) => addDays(today, (WEEKDAYS[m[1].toLowerCase()] - ((today.getDay() + 6) % 7) + 7) % 7 || 7),
    ],
  ]);
}

function minutes(h: string, m: string | undefined, half: string | undefined): number | null {
  let hour = Number(h);
  const min = Number(m ?? 0);
  if (half) {
    if (hour < 1 || hour > 12) return null;
    hour = (hour % 12) + (half.toLowerCase().startsWith("p") ? 12 : 0);
  }
  return hour > 24 || min > 59 || hour * 60 + min > 1440 ? null : hour * 60 + min;
}

function takeTime(text: string) {
  const at = "(?:(?:at|um|ab|from|von)\\s+)?";
  const time = "(\\d{1,2})(?:[:.](\\d{2}))?";
  const half = "([ap]\\.?m\\.?)";
  const to = "\\s*(?:-|–|—|to|until|till|bis)\\s*";
  const span = (s: number | null, e: number | null) => (s === null || e === null ? null : { start: s, end: e > s ? e : e + 1440 });
  return take<{ start: number; end: number | null }>(text, [
    // Ranges: "14-16 Uhr", "2–4pm", "from 9:30 to 11:00"
    [word(`${at}${time}\\s*(?:uhr)?${to}${time}\\s*uhr`), (m) => span(minutes(m[1], m[2], undefined), minutes(m[3], m[4], undefined))],
    [word(`${at}${time}\\s*${half}?${to}${time}\\s*${half}`), (m) => {
      const end = minutes(m[4], m[5], m[6]);
      let start = minutes(m[1], m[2], m[3] ?? m[6]);
      // "11-1pm" starts in the morning.
      if (!m[3] && start !== null && end !== null && start >= end) start -= 720;
      return span(start, end);
    }],
    [word(`${at}(\\d{1,2}):(\\d{2})${to}(\\d{1,2}):(\\d{2})`), (m) => span(minutes(m[1], m[2], undefined), minutes(m[3], m[4], undefined))],
    // Single times need a sign that they are one: ":", "Uhr", "am/pm" or "at 14".
    [word(`${at}${time}\\s*${half}`), (m) => point(minutes(m[1], m[2], m[3]))],
    [word(`${at}${time}\\s*uhr(?:\\s*(\\d{2}))?`), (m) => point(minutes(m[1], m[2] ?? m[3], undefined))],
    [word(`${at}(\\d{1,2}):(\\d{2})`), (m) => point(minutes(m[1], m[2], undefined))],
    [word("(?:at|um)\\s+(\\d{1,2})"), (m) => point(minutes(m[1], undefined, undefined))],
    [word("(?:at noon|noon)"), () => point(720)],
  ]);
}
const point = (start: number | null) => (start === null || start === 1440 ? null : { start, end: null });

/** Null when the text names neither a day nor a time. */
export function recognize(text: string, now: Date): Recognized | null {
  const time = takeTime(text);
  const day = takeDay(time?.rest ?? text, now);
  if (!time && !day) return null;
  let title = (day?.rest ?? time!.rest).replace(/\(\s*\)/g, " ").replace(/\s+/g, " ").replace(/\s+([,.;!?)])/g, "$1").replace(/^[\s,;–-]+/, "");
  // Words that led to the day or time and now lead nowhere.
  for (let before = ""; before !== title; ) {
    before = title;
    title = title.replace(/[\s,;–-]+$/, "").replace(/(^|\s)(?:at|on|um|am|ab|von|from)$/iu, "$1");
  }
  return { title, day: day?.value ?? null, start: time?.value.start ?? null, end: time?.value.end ?? null };
}
