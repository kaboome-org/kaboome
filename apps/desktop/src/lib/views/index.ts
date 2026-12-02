// All calendar views. The app knows them only through this list.
import type { Component } from "svelte";
import { startOfDay, startOfWeek } from "../dates";
import DayStrip from "./DayStrip.svelte";
import { stripRange } from "./strip";
import type { ViewProps } from "./types";
import type { Key } from "../i18n/en";

export interface CalendarView {
  /** Stored as the user's choice. */
  id: string;
  /** i18n key of the name shown in the menu. */
  label: Key;
  /** Days visible at once. */
  days: number;
  /** First day to show so that `d` is in view (e.g. the Monday of its week). */
  startFor: (d: Date) => Date;
  /** Days ‹ › move. */
  step: number;
  /** Data the view needs when it starts at `start`: [from, to). */
  range: (start: Date) => [Date, Date];
  component: Component<ViewProps>;
}

export const VIEWS: CalendarView[] = [
  {
    id: "week",
    label: "view.week",
    days: 7,
    startFor: startOfWeek,
    step: 7,
    range: (s) => stripRange(s, 7),
    component: DayStrip,
  },
  {
    id: "3days",
    label: "view.3days",
    days: 3,
    startFor: startOfDay,
    step: 3,
    range: (s) => stripRange(s, 3),
    component: DayStrip,
  },
  {
    id: "day",
    label: "view.day",
    days: 1,
    startFor: startOfDay,
    step: 1,
    range: (s) => stripRange(s, 1),
    component: DayStrip,
  },
];

const KEY = "kaboome.view";

/** 7 days on a desktop, 3 on a phone, unless the user picked something else here. */
export function initialView(): CalendarView {
  let saved: string | null = null;
  try {
    saved = localStorage.getItem(KEY);
  } catch {
    /* no storage: default */
  }
  const fallback = window.matchMedia("(max-width: 760px)").matches ? "3days" : "week";
  return VIEWS.find((v) => v.id === saved) ?? VIEWS.find((v) => v.id === fallback)!;
}

export function rememberView(v: CalendarView) {
  try {
    localStorage.setItem(KEY, v.id);
  } catch {
    /* per device convenience only */
  }
}
