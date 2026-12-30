<script lang="ts">
  // The task list: by day (today, tomorrow, later) or by category. It only shows
  // and reports; loading and saving stay in the app.
  import type { TaskDto } from "./api";
  import { dayKey, parseDay } from "./api";
  import { accountStyle } from "./accounts.svelte";
  import Checklist from "./Checklist.svelte";
  import { addDays, fmtDayMonth, fmtMinutes, sameDay, startOfDay } from "./dates";
  import { t } from "./i18n/index.svelte";
  import Icon from "./Icon.svelte";
  import { goalLabel, groupByCategory, groupByDay, prioLabel, type TaskGroup } from "./tasks";

  let {
    tasks,
    clock,
    onEdit,
    onNew,
    onStart,
    onPause,
    onDone,
    onCommit,
    onLog,
    onSplit,
    onStep,
    onLeft,
    onError,
  }: {
    /** Open tasks only. */
    tasks: TaskDto[];
    /** Ticks, for the running time and the change of day. */
    clock: number;
    onEdit: (task: TaskDto) => void;
    onNew: () => void;
    onStart: (task: TaskDto, anchor: DOMRect) => void;
    onPause: (task: TaskDto) => void;
    onDone: (task: TaskDto, anchor: DOMRect) => void;
    /** `null`: back to the list. */
    onCommit: (task: TaskDto, day: Date | null) => void;
    onLog: (task: TaskDto) => void;
    onSplit: (task: TaskDto) => void;
    onStep: (task: TaskDto, key: string, delta: number) => Promise<void>;
    onLeft: (task: TaskDto, key: string, minutes: number) => Promise<void>;
    onError: (message: string) => void;
  } = $props();

  const MODE_KEY = "kaboome.taskListMode";
  function savedMode(): "days" | "categories" {
    try {
      return localStorage.getItem(MODE_KEY) === "categories" ? "categories" : "days";
    } catch {
      return "days";
    }
  }
  let mode = $state(savedMode());
  function setMode(m: typeof mode) {
    mode = m;
    try {
      localStorage.setItem(MODE_KEY, m);
    } catch {
      /* per device convenience only */
    }
  }

  const groups = $derived(mode === "days" ? groupByDay(tasks, new Date(clock)) : groupByCategory(tasks));
  /** The next days to commit a task to, from the menu. */
  const nextDays = $derived(Array.from({ length: 8 }, (_, i) => addDays(startOfDay(new Date(clock)), i)));
  const fmtDay = (d: Date) => (sameDay(d, new Date(clock)) ? t("alarm.today") : fmtDayMonth(d));
  const runningMin = (task: TaskDto) =>
    task.running_since ? Math.max(0, Math.floor((clock - Date.parse(task.running_since)) / 60_000)) : 0;
  const committed = (task: TaskDto) => (task.repeat ? !!task.moved : !!task.day);
  const rect = (e: Event) => (e.currentTarget as HTMLElement).getBoundingClientRect();

  /** The task whose day menu is open. */
  let menu = $state<string | null>(null);
  function commit(task: TaskDto, day: Date | null) {
    menu = null;
    onCommit(task, day);
  }

  // Dropping a task on a day in the list commits it to that day.
  const DRAG = "text/x-kaboome-task";
  let dropTarget = $state<string | null>(null);
  function drop(e: DragEvent, g: TaskGroup) {
    dropTarget = null;
    const uid = e.dataTransfer?.getData(DRAG);
    const task = uid ? tasks.find((x) => x.work_uid === uid) : undefined;
    if (!task || mode !== "days") return;
    e.preventDefault();
    if (g.day) commit(task, g.day);
    else if (committed(task)) commit(task, null);
  }
</script>

<div class="segmented" role="group" aria-label={t("side.listMode")}>
  <button class:on={mode === "days"} aria-pressed={mode === "days"} onclick={() => setMode("days")}>{t("side.byDay")}</button>
  <button class:on={mode === "categories"} aria-pressed={mode === "categories"} onclick={() => setMode("categories")}>{t("side.byCategory")}</button>
</div>

{#if tasks.length === 0}<p class="empty">{t("tasks.empty")}</p>{/if}

<div class="groups" class:days={mode === "days"}>
  {#each groups as g (g.key)}
    <!-- With nothing in the list the headings only add noise. -->
    {#if tasks.length}
      <section
        class:drop={dropTarget === g.key}
        aria-label={g.label}
        ondragover={(e) => {
          if (mode !== "days" || !e.dataTransfer?.types.includes(DRAG)) return;
          e.preventDefault();
          dropTarget = g.key;
        }}
        ondragleave={() => (dropTarget = null)}
        ondrop={(e) => drop(e, g)}
      >
        <h4>{#if g.group}<Icon name="people" size={15} />{/if}{g.label} <span>{g.tasks.length || ""}</span></h4>
        {#if g.tasks.length === 0}
          <p class="none">{t("side.nothingYet")}</p>
        {:else}
          <ul>
            {#each g.tasks as task (task.work_uid)}
              <li
                class:late={task.notice === "overdue" || task.notice === "dayAfterDue"}
                class:running={!!task.running_since}
                class:other={task.taken_by_other}
                draggable="true"
                ondragstart={(e) => {
                  e.dataTransfer?.setData(DRAG, task.work_uid);
                  if (e.dataTransfer) e.dataTransfer.effectAllowed = "move";
                }}
              >
                <button class="ring" class:on={task.done} role="checkbox" aria-checked={task.done} onclick={(e) => onDone(task, rect(e))} aria-label={t("side.taskDone", { title: task.title })}>
                  <span><Icon name="check" size={12} stroke={3.4} /></span>
                </button>
                <button class="task" onclick={() => onEdit(task)} aria-label={t("side.editTask", { title: task.title })}>
                  <span class="title">
                    {#if prioLabel(task.priority) && task.priority <= 4}<span class="prio {prioLabel(task.priority)}">{prioLabel(task.priority)}</span>{/if}{task.title}
                  </span>
                  <span class="meta">
                    <i class="dot" style={accountStyle(task.account)} aria-hidden="true"></i>
                    <span>
                      {fmtMinutes(task.duration_min)}{#if task.goal}&nbsp;· {goalLabel(task.goal)}{:else if task.repeat}&nbsp;· {t("strip.recurring")}{/if}
                      {#if task.due && !task.repeat}· {t("side.due", { date: fmtDayMonth(new Date(task.due)) })}{/if}
                      {#if task.running_since}· <b class="run">{t("work.running", { time: fmtMinutes(runningMin(task)) })}</b>
                      {:else if task.worked_min > 0}· {t("work.worked", { time: fmtMinutes(task.worked_min) })}{/if}
                      {#if task.taken_by_other}· {t("side.takenByOther")}{/if}
                      {#if task.notice === "noDay"}· <b>{t("side.noticeNoDay")}</b>{/if}
                      {#if task.notice === "dayAfterDue"}· <b>{t("side.noticeDayAfterDue")}</b>{/if}
                      {#if task.notice === "overdue"}· <b>{t("side.noticeOverdue")}</b>{/if}
                    </span>
                  </span>
                </button>
                <button
                  class="day"
                  class:set={committed(task)}
                  onclick={() => (menu = menu === task.work_uid ? null : task.work_uid)}
                  aria-expanded={menu === task.work_uid}
                  aria-label={t("side.commit", { title: task.title })}
                  title={t("side.commit", { title: task.title })}
                >
                  {#if task.day && (mode === "categories" || task.moved || g.key === "later")}<span>{fmtDay(parseDay(task.day))}</span>{/if}
                  <Icon name="calendarAdd" />
                </button>
                {#if task.running_since}
                  <button class="play pause" onclick={() => onPause(task)} title={t("work.pauseLabel", { title: task.title })} aria-label={t("work.pauseLabel", { title: task.title })}><Icon name="pause" size={16} stroke={2.6} /></button>
                {:else}
                  <button class="play" onclick={(e) => onStart(task, rect(e))} title={t("work.start")} aria-label={t("work.startLabel", { title: task.title })}><Icon name="play" size={16} /></button>
                {/if}
                {#if menu === task.work_uid}
                  <div class="menu" role="group" aria-label={t("side.commit", { title: task.title })}>
                    {#each nextDays as d (d.getTime())}
                      <button class="option" class:on={task.day === dayKey(d)} onclick={() => commit(task, d)}>{fmtDay(d)}</button>
                    {/each}
                    {#if committed(task)}<button class="btn text" onclick={() => commit(task, null)}>{t(task.repeat ? "side.unmove" : "side.uncommit")}</button>{/if}
                  </div>
                {/if}
                {#if task.notice === "overdue"}
                  <div class="menu">
                    <button class="option" onclick={() => onLog(task)}>{t("side.log")}</button>
                    <button class="option" onclick={() => onSplit(task)}>{t("side.split")}</button>
                  </div>
                {/if}
                {#if task.checklist.lines.length || task.checklist.error}
                  <div class="lines">
                    <Checklist
                      checklist={task.checklist}
                      compact
                      onStep={(key, delta) => onStep(task, key, delta)}
                      onLeft={(key, minutes) => onLeft(task, key, minutes)}
                      {onError}
                    />
                  </div>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
      </section>
    {/if}
  {/each}
</div>
<button class="btn text add" onclick={onNew} title={t("side.newTaskKey")}><Icon name="plus" />{t("tasks.add")}</button>

<style>
  .segmented {
    margin-bottom: 4px;
  }
  .segmented > button {
    min-height: 32px;
    font-size: 13px;
  }
  .empty {
    color: var(--text-soft);
    text-align: center;
    line-height: 1.5;
    margin: 0;
    padding: 48px 24px 24px;
  }
  .none {
    color: var(--text-soft);
    font-size: 13px;
    margin: 0;
    padding: 4px 8px 8px;
  }
  section {
    border-radius: var(--radius);
    break-inside: avoid;
  }
  section.drop {
    outline: 2px dashed var(--accent);
    outline-offset: -2px;
    background: color-mix(in srgb, var(--accent) 8%, transparent);
  }
  h4 {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 14px 8px 4px;
    font-size: 13px;
    font-weight: 600;
    color: var(--text-soft);
  }
  h4 span {
    font-weight: 500;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    border-radius: var(--radius);
    padding: 4px 4px 4px 0;
    min-height: 48px;
    cursor: grab;
  }
  li:hover {
    background: var(--bg-hover);
  }
  li.other {
    opacity: 0.65;
  }
  li.running {
    background: var(--accent-soft);
    color: var(--on-accent-soft);
  }
  li.late {
    background: var(--danger-soft);
  }
  .ring,
  .play,
  .day {
    flex: none;
    border: 0;
    background: none;
    padding: 0;
    min-width: 36px;
    height: 40px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--text-soft);
  }
  .ring span {
    width: 20px;
    height: 20px;
    border-radius: 50%;
    border: 2px solid var(--text-soft);
    display: grid;
    place-items: center;
    color: transparent;
  }
  .ring:hover span {
    border-color: var(--accent);
    color: var(--accent);
  }
  .ring.on span {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--on-accent);
  }
  .task {
    flex: 1;
    min-width: 0;
    border: 0;
    background: none;
    padding: 2px 4px;
    text-align: left;
  }
  .title {
    display: block;
    font-weight: 500;
    line-height: 1.3;
    overflow-wrap: anywhere;
  }
  .meta {
    display: flex;
    align-items: baseline;
    gap: 6px;
    font-size: 13px;
    color: var(--text-soft);
  }
  .running .meta {
    color: inherit;
  }
  .meta b {
    font-weight: 600;
    color: var(--danger);
  }
  .meta b.run {
    color: inherit;
  }
  .dot {
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: 3px;
    background: var(--acc, var(--cal-0));
  }
  .prio {
    font-size: 11px;
    font-weight: 700;
    border-radius: 6px;
    padding: 1px 5px;
    margin-right: 6px;
    background: var(--warn-soft);
    color: var(--warn);
  }
  .prio.P1 {
    background: var(--danger-soft);
    color: var(--danger);
  }
  .late .prio.P1 {
    background: var(--surface);
  }
  .day {
    gap: 4px;
    padding: 0 6px;
    font-size: 12px;
    font-weight: 600;
  }
  .day.set {
    color: var(--accent);
  }
  .running .day,
  .running .ring {
    color: inherit;
  }
  .running .ring span {
    border-color: var(--on-accent-soft);
  }
  .play {
    width: 32px;
    min-width: 32px;
    height: 32px;
    border-radius: 50%;
    color: var(--accent);
  }
  .play:hover,
  .play.pause {
    background: var(--accent);
    color: var(--on-accent);
  }
  .menu,
  .lines {
    order: 5;
    flex-basis: 100%;
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    padding: 4px 8px 8px 40px;
  }
  .lines {
    display: block;
    padding-block: 0 6px;
  }
  .menu .option {
    background: var(--surface);
    color: var(--text);
  }
  .menu .option.on {
    background: var(--accent);
    color: var(--on-accent);
  }
  .add {
    display: flex;
    align-items: center;
    gap: 12px;
    margin-top: 6px;
    padding-inline: 10px 18px;
  }
  /* Phones: each group is a card, targets are larger. */
  @media (max-width: 760px) {
    h4 {
      margin: 18px 12px 6px;
      font-size: 14px;
    }
    ul {
      background: var(--surface);
      border-radius: 22px;
      padding: 4px;
    }
    li {
      min-height: 60px;
      border-radius: 18px;
    }
    .title {
      font-size: 16px;
    }
    .ring,
    .day {
      min-width: 44px;
      height: 44px;
    }
    .play {
      width: 40px;
      height: 40px;
    }
    .none {
      padding-inline: 12px;
    }
  }
</style>
