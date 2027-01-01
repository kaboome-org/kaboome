<script lang="ts">
  // A new event, task, focus time or state in a few seconds. Day and time in the title are
  // recognized and offered. Everything else is behind "More options".
  import { onMount, untrack } from "svelte";
  import { accountLabel, accountStyle, accounts } from "./accounts.svelte";
  import { emptyEvent, emptyTask, type EventDto, type StateDto, type TaskDto } from "./api";
  import { addDays, fmtDayMonth, fmtMinutes, fromDateInput, fromLocalInput, startOfDay, toDateInput, toLocalInput } from "./dates";
  import Dialog from "./Dialog.svelte";
  import { t } from "./i18n/index.svelte";
  import Icon from "./Icon.svelte";
  import MomentField from "./MomentField.svelte";
  import { recognize } from "./recognize";
  import SpanField from "./SpanField.svelte";
  import { dateOf, minuteOfDay, minutesBetween, momentOf, type Span } from "./when";

  export type QuickType = "event" | "task" | "focus" | "state";

  let {
    type: firstType,
    start,
    end = null,
    allDay: firstAllDay = false,
    at,
    onSaveEvent,
    onSaveTask,
    onSaveFocus,
    onSaveState,
    onMoreEvent,
    onMoreTask,
    onMoreState,
    onDraft,
    onClose,
  }: {
    type: QuickType;
    start: Date;
    end?: Date | null;
    allDay?: boolean;
    at: { x: number; y: number };
    onSaveEvent: (e: EventDto) => Promise<void>;
    onSaveTask: (t: TaskDto) => Promise<void>;
    onSaveFocus: (account: string, start: Date, end: Date) => Promise<void>;
    onSaveState: (s: StateDto) => Promise<void>;
    onMoreEvent: (e: EventDto) => void;
    onMoreTask: (t: TaskDto) => void;
    onMoreState: (s: StateDto) => void;
    /** What the calendar shows meanwhile. */
    onDraft: (draft: { start: Date; end: Date; title: string } | null) => void;
    onClose: () => void;
  } = $props();

  let type = $state(untrack(() => firstType));
  let title = $state("");
  let allDay = $state(untrack(() => firstAllDay));
  const last = untrack(() => end ?? (firstAllDay ? start : new Date(start.getTime() + 3_600_000)));
  let span = $state<Span>(untrack(() => ({ start: toLocalInput(start.toISOString()), end: toLocalInput(last.toISOString()) })));
  let account = $state("private");
  let duration = $state(30);
  let due = $state("");
  let busy = $state(false);
  let error = $state("");
  let input: HTMLInputElement;
  onMount(() => {
    input.focus();
    return () => onDraft(null);
  });

  const TYPES = [["event", "side.newEvent"], ["task", "side.newTask"], ["focus", "quick.focusShort"], ["state", "strip.state"]] as const;
  const DURATIONS = [15, 30, 60, 120];
  const KINDS = ["quick.sick", "quick.away", "quick.kids"] as const;
  const placeholder = $derived(t(type === "event" ? "quick.event" : type === "task" ? "quick.task" : type === "focus" ? "quick.focus" : "quick.state"));

  /** A day or time that is meant as text ("Monday review"): not offered again. */
  let declined = $state("");
  const read = $derived(type === "state" ? null : recognize(title, new Date()));
  const meaning = $derived(read ? `${read.day?.getTime()} ${read.start} ${read.end}` : "");
  const found = $derived(read && meaning !== declined ? read : null);
  const foundText = $derived.by(() => {
    if (!found) return "";
    const day = fmtDayMonth(found.day ?? fromDateInput(dateOf(span.start)));
    const clock = (m: number) => momentOf("2000-01-01", m).slice(11);
    const time = found.start === null ? "" : `, ${clock(found.start)}${found.end === null ? "" : ` – ${clock(found.end)}`}`;
    return type === "task" ? t("quick.dueBy", { when: day + time }) : day + time;
  });
  function useFound() {
    if (!found) return;
    const day = toDateInput(found.day ?? fromDateInput(dateOf(span.start)));
    if (type === "task") due = momentOf(day, found.start ?? 18 * 60);
    else {
      const from = found.start ?? minuteOfDay(span.start);
      const length = found.end !== null ? found.end - from : Math.max(15, minutesBetween(span.start, span.end));
      if (found.start !== null) allDay = false;
      span = { start: momentOf(day, from), end: momentOf(day, from + (allDay ? 0 : length)) };
    }
    title = found.title;
    input.focus();
  }

  $effect(() => {
    if (type === "focus") onDraft({ start: new Date(span.start), end: new Date(span.end), title: t("strip.focus") });
    else if (type !== "event" || allDay) onDraft(null);
    else onDraft({ start: new Date(span.start), end: new Date(span.end), title: title.trim() });
  });

  function asEvent(): EventDto {
    const e = emptyEvent(allDay ? fromDateInput(dateOf(span.start)) : new Date(span.start), allDay);
    e.end = (allDay ? addDays(fromDateInput(dateOf(span.end)), 1) : new Date(span.end)).toISOString();
    return { ...e, title: title.trim(), account };
  }
  const asTask = (): TaskDto => ({ ...emptyTask(), title: title.trim(), duration_min: duration, due: fromLocalInput(due) });
  const asState = (): StateDto => ({
    uid: "",
    title: title.trim(),
    notes: "",
    start: startOfDay(fromDateInput(dateOf(span.start))).toISOString(),
    end: addDays(fromDateInput(dateOf(span.end)), 1).toISOString(),
    rules: [],
  });

  /** Focus time has no title: what it is for, is chosen among the tasks. */
  const ready = $derived(type === "focus" ? !title.trim() : !!title.trim());

  async function save() {
    // Enter first takes over what was recognized, so it is never lost by accident.
    if (found) return useFound();
    if (!ready || busy) return;
    busy = true;
    error = "";
    try {
      if (type === "event") await onSaveEvent(asEvent());
      else if (type === "task") await onSaveTask(asTask());
      else if (type === "focus") await onSaveFocus(account, new Date(span.start), new Date(span.end));
      else await onSaveState(asState());
      onClose();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }
  /** The title is outside the form, in the head of the dialog. */
  function onEnter(e: KeyboardEvent) {
    if (e.key !== "Enter" || e.metaKey || e.ctrlKey || e.isComposing) return;
    e.preventDefault();
    void save();
  }
  /** Everything typed goes along as it is; nothing is cut out unasked. */
  function more() {
    if (type === "event") onMoreEvent(asEvent());
    else if (type === "task") onMoreTask(asTask());
    else onMoreState(asState());
  }
</script>

{#snippet heading()}
  <input class="headline" {placeholder} aria-label={type === "state" ? t("state.name") : type === "focus" ? t("quick.when") : t("event.title")} bind:value={title} bind:this={input} autocomplete="off" onkeydown={onEnter} />
{/snippet}

<Dialog label={t("quick.title")} {at} width={400} {onClose} onSubmit={save} {heading}>
  <form
    onsubmit={(e) => {
      e.preventDefault();
      void save();
    }}
  >
    {#if found}
      <div class="found">
        <button type="button" class="btn tonal" onclick={useFound}>{t("quick.found", { when: foundText })}</button>
        <button type="button" class="btn text" onclick={() => { declined = meaning; input.focus(); }}>{t("quick.keep")}</button>
      </div>
    {/if}
    <div class="segmented" role="radiogroup" aria-label={t("quick.type")}>
      {#each TYPES as [id, label] (id)}
        <button type="button" role="radio" aria-checked={type === id} class={{ on: type === id }} onclick={() => (type = id)}>{t(label)}</button>
      {/each}
    </div>

    {#if type === "event" || type === "focus"}
      <SpanField {span} allDay={allDay && type === "event"} onChange={(next) => (span = next)} />
      <div class="line" role="radiogroup" aria-label={t("event.calendar")}>
        {#each accounts.list as a (a.account)}
          <button type="button" class={["option", { on: account === a.account }]} role="radio" aria-checked={account === a.account} onclick={() => (account = a.account)}><i style={accountStyle(a.account)} aria-hidden="true"></i>{accountLabel(a.account)}</button>
        {/each}
      </div>
      {#if type === "focus"}
        <p class="hint" role="status">{t(title.trim() && !found ? "quick.focusNoTitle" : "quick.focusHint")}</p>
      {/if}
    {:else if type === "task"}
      <div class="line even" role="radiogroup" aria-label={t("task.effort")}>
        {#each DURATIONS as d (d)}
          <button type="button" class={["option", { on: duration === d }]} role="radio" aria-checked={duration === d} onclick={() => (duration = d)}>{fmtMinutes(d)}</button>
        {/each}
      </div>
      <MomentField value={due} label={t("task.deadline")} empty={t("task.noDeadline")} time="18:00" onChange={(v) => (due = v)} />
    {:else}
      <div class="line">
        {#each KINDS as k (k)}
          <button type="button" class={["option", { on: title === t(k) }]} onclick={() => (title = t(k))}>{t(k)}</button>
        {/each}
      </div>
      <SpanField {span} allDay onChange={(next) => (span = next)} />
    {/if}
    {#if error}<div class="error" role="alert">{error}</div>{/if}
    <div class="actions">
      {#if type !== "focus"}<button type="button" class="btn text" onclick={more}>{t("quick.more")}</button>{/if}
      <button class="btn primary" disabled={busy || !(ready || found)}>{#if found}<Icon name="check" size={16} stroke={2.6} />{/if}{t(found ? "rrule.apply" : "common.save")}</button>
    </div>
  </form>
</Dialog>

<style>
  form {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .headline {
    flex: 1;
    min-width: 0;
    margin-bottom: 8px;
    font-size: 20px;
  }
  .found {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }
  .found .btn {
    text-align: left;
    font-size: 13px;
    padding-inline: 14px;
  }
  .segmented > button {
    padding: 0 6px;
    font-size: 13px;
  }
  .line {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .even .option {
    flex: 1;
    padding: 0 4px;
  }
  i {
    width: 12px;
    height: 12px;
    border-radius: 4px;
    background: var(--acc);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 4px;
  }
  .actions .btn {
    min-height: 44px;
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .hint {
    margin: 0;
    font-size: 13px;
    line-height: 1.45;
    color: var(--text-soft);
  }
  .error {
    background: var(--danger-soft);
    color: var(--danger);
    border-radius: var(--radius);
    padding: 10px 14px;
  }
  @media (max-width: 760px) {
    .headline {
      font-size: 24px;
    }
    .option {
      min-height: 44px;
    }
    .actions {
      flex-direction: column-reverse;
      gap: 8px;
    }
    .actions .btn {
      min-height: 52px;
      justify-content: center;
      font-size: 16px;
    }
  }
</style>
