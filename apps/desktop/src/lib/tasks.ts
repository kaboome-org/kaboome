// How the task list is split into groups. Pure, so it can be tested without
// the component (TaskList.svelte) that draws it.
import { accountLabel } from "./accounts.svelte";
import { dayKey, type TaskDto } from "./api";
import { addDays, startOfDay } from "./dates";
import { t } from "./i18n/index.svelte";

export interface TaskGroup {
  key: string;
  label: string;
  /** Tasks shared with a group of people. */
  group: boolean;
  /** Dropping a task here commits it to this day; `null`: takes it back. */
  day: Date | null;
  tasks: TaskDto[];
}

/** On how many days of a week at most a rule lets a task happen (as `goal::most_days` in
 *  Rust): a goal makes sense only below that. */
export function mostDays(rule: string | null): number {
  if (!rule) return 0;
  const part = (k: string) => rule.split(";").find((p) => p.startsWith(k + "="))?.slice(k.length + 1);
  switch (part("FREQ")) {
    case "DAILY":
      return Math.ceil(7 / Math.min(7, Number(part("INTERVAL") ?? 1)));
    case "WEEKLY":
      return Math.min(7, part("BYDAY")?.split(",").length ?? 1);
    default:
      return 1;
  }
}

/** "2 of 3 this week"; of a coming week only what is planned: "3 days a week". */
export function goalLabel(g: NonNullable<TaskDto["goal"]>): string {
  return g.this_week ? t("task.goalWeek", { done: g.done, target: g.target }) : t("task.goalEvery", { target: g.target });
}

/** `YYYY-MM-DD` sorts as plain text; without a day at the end. (Not with
 *  `localeCompare`: that puts signs like "~" before the digits.) */
function byCommittedDay(a: TaskDto, b: TaskDto): number {
  const [x, y] = [a.day ?? "~", b.day ?? "~"];
  return x < y ? -1 : x > y ? 1 : 0;
}

/** By day: today (with what is left from earlier days or running), tomorrow, later. */
export function groupByDay(open: TaskDto[], now: Date): TaskGroup[] {
  const today = startOfDay(now);
  const tomorrow = addDays(today, 1);
  const [todayKey, tomorrowKey] = [dayKey(today), dayKey(tomorrow)];
  const groups: TaskGroup[] = [
    { key: "today", label: t("side.today"), group: false, day: today, tasks: [] },
    { key: "tomorrow", label: t("side.tomorrow"), group: false, day: tomorrow, tasks: [] },
    { key: "later", label: t("side.later"), group: false, day: null, tasks: [] },
  ];
  for (const task of open) {
    const i = task.running_since || (task.day && task.day <= todayKey) ? 0 : task.day === tomorrowKey ? 1 : 2;
    groups[i].tasks.push(task);
  }
  // Later: committed ones by day first, then the rest as before.
  groups[2].tasks.sort(byCommittedDay);
  return groups;
}

/** By category: the user's own, then "Other", then one per group of people. */
export function groupByCategory(open: TaskDto[]): TaskGroup[] {
  const groups = new Map<string, TaskGroup>();
  const seen = new Set<string>();
  for (const task of open) {
    // A routine once, with its first open occurrence.
    if (seen.has(task.uid)) continue;
    seen.add(task.uid);
    const key = task.group ? `group:${task.account}` : `cat:${task.category}`;
    const label = task.group ? accountLabel(task.account) : task.category || t("side.uncategorized");
    if (!groups.has(key)) groups.set(key, { key, label, group: task.group, day: null, tasks: [] });
    groups.get(key)!.tasks.push(task);
  }
  const rank = (g: TaskGroup) => (g.group ? 2 : g.key === "cat:" ? 1 : 0);
  const list = [...groups.values()].sort((a, b) => rank(a) - rank(b) || a.label.localeCompare(b.label));
  for (const g of list) g.tasks.sort(byCommittedDay);
  return list;
}

/** P1 (most urgent) to P4; empty without a priority. */
export function prioLabel(p: number): string {
  if (p === 0) return "";
  return p <= 2 ? "P1" : p <= 4 ? "P2" : p <= 6 ? "P3" : "P4";
}
