<script lang="ts">
  // Choosing the tasks of a day. Kaboome shows how they compare with the
  // appointments of that day; it chooses nothing by itself (docs/PRINCIPLES.md, 2).
  import { api, dayKey, type CalItem, type TaskDto } from "./api";
  import { accountStyle } from "./accounts.svelte";
  import { addDays, fmtDayMonth, fmtMinutes, startOfDay } from "./dates";
  import Dialog from "./Dialog.svelte";
  import { t, tn } from "./i18n/index.svelte";
  import Icon from "./Icon.svelte";

  let {
    tasks,
    onApply,
    onAssistant,
    onClose,
  }: {
    /** Open tasks. */
    tasks: TaskDto[];
    onApply: (changes: { task: TaskDto; day: Date | null }[]) => Promise<void>;
    /** Desktop: let the assistant suggest a plan. */
    onAssistant?: () => void;
    onClose: () => void;
  } = $props();

  const today = startOfDay(new Date());
  // In the evening the day to plan is tomorrow.
  let day = $state(new Date().getHours() >= 17 ? addDays(today, 1) : today);
  const key = $derived(dayKey(day));
  const days = Array.from({ length: 5 }, (_, i) => addDays(today, i));
  /** What was ticked or unticked for the day shown. */
  let changed = $state<Record<string, boolean>>({});
  const on = (x: TaskDto) => changed[x.work_uid] ?? x.day === key;
  /** Without a deadline at the end. */
  const dueAt = (x: TaskDto) => (x.due ? Date.parse(x.due) : 8e15);
  /** Routines have their own days, so only the ones already on this day appear. */
  const list = $derived(
    tasks.filter((x) => !x.taken_by_other && (!x.repeat || x.day === key)).sort((a, b) => Number(b.day === key) - Number(a.day === key) || dueAt(a) - dueAt(b)),
  );
  const effort = $derived(list.filter(on).reduce((n, x) => n + Math.max(0, x.duration_min - x.worked_min), 0));
  const changes = $derived(list.filter((x) => !x.repeat && x.work_uid in changed && changed[x.work_uid] !== (x.day === key)).map((task) => ({ task, day: changed[task.work_uid] ? day : null })));

  let items = $state<CalItem[] | null>(null);
  $effect(() => {
    const [from, to] = [day, addDays(day, 1)];
    items = null;
    api.calendar(from, to).then((next) => {
      if (from === day) items = next;
    }, () => {});
  });
  /** Appointments of the day, overlaps counted once. */
  const booked = $derived.by(() => {
    const spans = (items ?? [])
      .filter((i) => i.kind === "event" && i.busy && !i.all_day)
      .map((i) => [Math.max(Date.parse(i.start), day.getTime()), Math.min(Date.parse(i.end), addDays(day, 1).getTime())])
      .sort((a, b) => a[0] - b[0]);
    let [sum, reached] = [0, 0];
    for (const [s, e] of spans) {
      sum += Math.max(0, e - Math.max(s, reached));
      reached = Math.max(reached, e);
    }
    return Math.round(sum / 60_000);
  });

  function facts(x: TaskDto): string {
    const parts = [fmtMinutes(x.duration_min)];
    if (x.repeat) parts.push(t("strip.recurring"));
    else if (x.due) parts.push(t("side.due", { date: fmtDayMonth(new Date(x.due)) }));
    if (x.day && x.day !== key) parts.push(t("plan.elsewhere", { day: fmtDayMonth(new Date(x.day + "T12:00")) }));
    return parts.join(" · ");
  }

  let busy = $state(false);
  async function apply() {
    if (!changes.length) return onClose();
    busy = true;
    await onApply(changes);
    busy = false;
    onClose();
  }
</script>

{#snippet footer()}
  {#if onAssistant}<button class="btn text" onclick={onAssistant}><Icon name="chat" size={18} />{t("plan.assistant")}</button><span class="spacer"></span>{/if}
  <button class="btn text" onclick={onClose}>{t("common.cancel")}</button>
  <button class="btn primary" onclick={apply} disabled={busy}>{changes.length ? tn("plan.apply", changes.length) : t("common.done")}</button>
{/snippet}

<Dialog label={t("plan.title")} title={t("plan.title")} width={540} {onClose} onSubmit={apply} {footer}>
  <div class="days" role="radiogroup" aria-label={t("plan.day")}>
    {#each days as d, i (i)}
      <button class={["option", { on: d.getTime() === day.getTime() }]} role="radio" aria-checked={d.getTime() === day.getTime()} onclick={() => { day = d; changed = {}; }}>{i === 0 ? t("side.today") : i === 1 ? t("side.tomorrow") : fmtDayMonth(d)}</button>
    {/each}
  </div>
  <p>{t("plan.hint")}</p>
  {#if list.length === 0}
    <p class="none">{t("plan.none")}</p>
  {:else}
    <ul>
      {#each list as x (x.work_uid)}
        <li>
          <label class={{ fixed: !!x.repeat }}>
            <input type="checkbox" checked={on(x)} disabled={!!x.repeat} onchange={(e) => (changed[x.work_uid] = e.currentTarget.checked)} />
            <span class="title">{x.title}
              <small><i style={accountStyle(x.account)} aria-hidden="true"></i>{facts(x)}</small>
            </span>
          </label>
        </li>
      {/each}
    </ul>
  {/if}
  <div class="sum" aria-live="polite">
    <strong>{t("plan.effort", { time: fmtMinutes(effort) })}</strong>
    <span>{items === null ? "…" : t("plan.booked", { time: fmtMinutes(booked) })}</span>
  </div>
</Dialog>

<style>
  p {
    margin: 0;
    color: var(--text-soft);
    line-height: 1.5;
  }
  .days {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  ul {
    list-style: none;
    margin: 0 -10px;
    padding: 0;
  }
  label {
    display: flex;
    align-items: center;
    gap: 14px;
    min-height: 56px;
    padding: 6px 10px;
    border-radius: var(--radius);
    cursor: pointer;
  }
  label:hover:not(.fixed) {
    background: var(--bg-hover);
  }
  input {
    width: 20px;
    height: 20px;
    margin: 0;
    flex: none;
  }
  .title {
    font-size: 15px;
    font-weight: 500;
    overflow-wrap: anywhere;
  }
  small {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 5px;
    font-size: 13px;
    font-weight: 400;
    color: var(--text-soft);
  }
  i {
    width: 8px;
    height: 8px;
    border-radius: 3px;
    background: var(--acc);
  }
  .none,
  .sum {
    background: var(--bg-hover);
    border-radius: 16px;
    padding: 14px 18px;
  }
  .sum strong {
    display: block;
    font-weight: 600;
  }
  .sum span {
    color: var(--text-soft);
    font-size: 13px;
  }
  .btn {
    display: inline-flex;
    align-items: center;
    gap: 8px;
  }
  .spacer {
    flex: 1;
  }
</style>
