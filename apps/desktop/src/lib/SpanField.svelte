<script lang="ts">
  // From when to when: day and times as buttons, the picker opens below them.
  import DatePanel from "./DatePanel.svelte";
  import { fmtDayMonth, fmtMinutes, fromDateInput, toDateInput } from "./dates";
  import { t } from "./i18n/index.svelte";
  import TimePanel from "./TimePanel.svelte";
  import { dateOf, endAt, minutesBetween, moveStart, timeOf, type Span } from "./when";

  let {
    span,
    allDay = false,
    onChange,
  }: {
    /** Whole days: only the days count, the last one included. */
    span: Span;
    allDay?: boolean;
    onChange: (next: Span) => void;
  } = $props();

  let open = $state<"day" | "from" | "to" | "endDay" | null>(null);
  const toggle = (k: typeof open) => (open = open === k ? null : k);
  const long = $derived(dateOf(span.start) !== dateOf(span.end));
  const length = $derived(minutesBetween(span.start, span.end));
  const thisYear = new Date().getFullYear();
  function day(v: string): string {
    const d = fromDateInput(dateOf(v));
    return fmtDayMonth(d) + (d.getFullYear() === thisYear ? "" : ` ${d.getFullYear()}`);
  }
  function pick(next: Span, stay = false) {
    if (!stay) open = null;
    onChange(next);
  }
  function endOn(d: string) {
    const end = `${d}T${timeOf(span.end)}`;
    pick({ start: span.start, end: !allDay && end <= span.start ? endAt(span.start, timeOf(span.end)) : end });
  }
</script>

<div class="when">
  <div class="fields">
    <button type="button" class={["field day", { open: open === "day" }]} aria-expanded={open === "day"} onclick={() => toggle("day")} aria-label={t("when.day", { day: day(span.start) })}>{day(span.start)}</button>
    {#if allDay}
      <span aria-hidden="true">–</span>
      <button type="button" class={["field day", { open: open === "endDay" }]} aria-expanded={open === "endDay"} onclick={() => toggle("endDay")} aria-label={t("when.endDay", { day: day(span.end) })}>{day(span.end)}</button>
    {:else}
      <span class="times">
        <button type="button" class={["field", { open: open === "from" }]} aria-expanded={open === "from"} onclick={() => toggle("from")} aria-label={t("when.from", { time: timeOf(span.start) })}>{timeOf(span.start)}</button>
        <span aria-hidden="true">–</span>
        <button type="button" class={["field", { open: open === "to" }]} aria-expanded={open === "to"} onclick={() => toggle("to")} aria-label={t("when.to", { time: timeOf(span.end) })}>{timeOf(span.end)}</button>
      </span>
      {#if long}
        <button type="button" class={["field day", { open: open === "endDay" }]} aria-expanded={open === "endDay"} onclick={() => toggle("endDay")} aria-label={t("when.endDay", { day: day(span.end) })}>{day(span.end)}</button>
      {/if}
      {#if length > 0}<span class="length">{fmtMinutes(length)}</span>{/if}
    {/if}
  </div>
  {#if open === "day"}
    <DatePanel value={dateOf(span.start)} onPick={(d) => pick(moveStart(span, `${d}T${timeOf(span.start)}`))} />
  {:else if open === "endDay"}
    <DatePanel value={dateOf(span.end)} min={dateOf(span.start)} onPick={endOn} />
  {:else if open === "from"}
    <TimePanel value={timeOf(span.start)} onPick={(time, stay) => pick(moveStart(span, `${dateOf(span.start)}T${time}`), stay)} />
  {:else if open === "to"}
    <TimePanel value={timeOf(span.end)} after={long && length > 1440 ? null : timeOf(span.start)} onPick={(time, stay) => pick({ start: span.start, end: long && length > 1440 ? `${dateOf(span.end)}T${time}` : endAt(span.start, time) }, stay)} />
    {#if !long}
      <button type="button" class="btn text more" onclick={() => { onChange({ start: span.start, end: `${toDateInput(new Date(fromDateInput(dateOf(span.end)).getTime() + 36 * 3_600_000))}T${timeOf(span.end)}` }); open = "endDay"; }}>{t("when.otherDay")}</button>
    {/if}
  {/if}
</div>

<style>
  .when {
    display: flex;
    flex-direction: column;
    gap: 10px;
    min-width: 0;
  }
  .fields {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }
  .times {
    flex: 1.4;
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 170px;
  }
  .field {
    flex: 1;
  }
  .field.day {
    min-width: 128px;
  }
  .length {
    color: var(--text-soft);
    white-space: nowrap;
  }
  @media (max-width: 760px) {
    .length {
      display: none;
    }
  }
  .more {
    align-self: flex-start;
  }
</style>
