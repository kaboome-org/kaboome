// Meetings that schedule themselves: pure helpers for the editor and the notices.
import type { EventDto, Meeting, MeetingWeek } from "./api";
import { toDateInput } from "./dates";
import { emailOf } from "./guests";

const pad = (n: number) => String(n).padStart(2, "0");
const WORKDAYS = [0, 1, 2, 3, 4];

/** What was typed for an event becomes the best time of a weekly meeting. */
export function fromEvent(e: EventDto, timezone: string): Meeting {
  const start = new Date(e.start);
  const day = (start.getDay() + 6) % 7;
  const length = Math.round((Date.parse(e.end) - start.getTime()) / 60_000);
  const days = WORKDAYS.includes(day) ? WORKDAYS : [...WORKDAYS, day];
  return {
    uid: "",
    title: e.title,
    guests: (e.attendees ?? []).map((a) => ({ address: emailOf(a.address), name: a.name, optional: a.optional })),
    account: e.account,
    minutes: e.all_day || length < 5 || length > 720 ? 30 : length,
    every: 1,
    first: toDateInput(start),
    best_day: day,
    best_at: e.all_day ? "10:00" : `${pad(start.getHours())}:${pad(start.getMinutes())}`,
    allowed: days.map((d) => ({ day: d, from: "09:00", to: "17:00" })),
    priority: 5,
    timezone,
    paused: false,
  };
}

/** The one range all days share, or null if they differ. */
export function sameHours(allowed: Meeting["allowed"]): { from: string; to: string } | null {
  const [a, ...rest] = allowed;
  return a && rest.every((h) => h.from === a.from && h.to === a.to) ? { from: a.from, to: a.to } : null;
}

/** Adds or removes a day; a new one gets the hours of the last. */
export function toggleDay(allowed: Meeting["allowed"], day: number): Meeting["allowed"] {
  if (allowed.some((h) => h.day === day)) return allowed.filter((h) => h.day !== day);
  const like = allowed.at(-1) ?? { from: "09:00", to: "17:00" };
  return [...allowed, { day, from: like.from, to: like.to }].sort((a, b) => a.day - b.day);
}

/** A time field knows no 24:00: midnight as an end is the end of the day. */
export const endShown = (to: string) => (to === "24:00" ? "00:00" : to);
export const endStored = (to: string) => (to === "00:00" ? "24:00" : to);

export interface Notice {
  meeting: Meeting;
  week: MeetingWeek;
}

/** What the user has to hear or decide. Decisions first: they are about the next two hours. */
export function notices(meetings: Meeting[]): Notice[] {
  const all = meetings.flatMap((meeting) => (meeting.weeks ?? []).map((week) => ({ meeting, week })));
  return [...all.filter((n) => n.week.question), ...all.filter((n) => n.week.news)];
}

/** The meeting an event belongs to. */
export function meetingOf(meetings: Meeting[], event: string): Meeting | undefined {
  return event ? meetings.find((m) => m.weeks?.some((w) => w.event === event)) : undefined;
}

/** How many invitations ending it calls back. */
export function toCancel(m: Meeting, now: Date): number {
  return (m.weeks ?? []).filter((w) => w.start && Date.parse(w.start) > now.getTime()).length;
}

/** An ordinary event in a skipped week, for "choose a time myself". */
export function asEvent(m: Meeting, week: MeetingWeek, now: Date): EventDto {
  const [y, mo, d] = week.monday.split("-").map(Number);
  const [h, min] = m.best_at.split(":").map(Number);
  let start = new Date(y, mo - 1, d + m.best_day, h, min);
  if (start <= now) start = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1, h, min);
  return {
    uid: "",
    title: m.title,
    location: "",
    notes: "",
    account: m.account,
    start: start.toISOString(),
    end: new Date(start.getTime() + m.minutes * 60_000).toISOString(),
    repeat: "",
    busy: true,
    encrypt: true,
    fixed: false,
    all_day: false,
    attendees: m.guests.map((g) => ({ address: `mailto:${g.address}`, name: g.name, status: "", resource: false, optional: g.optional })),
    invite: "open",
  };
}
