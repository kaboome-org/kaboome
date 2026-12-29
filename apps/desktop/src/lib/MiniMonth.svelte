<script lang="ts">
  // A month to pick a day from: in the side bar, and in the sheet on phones.
  import { untrack } from "svelte";
  import { addDays, fmtDayMonth, fmtMonth, sameDay } from "./dates";
  import { t } from "./i18n/index.svelte";
  import Icon from "./Icon.svelte";
  import { firstOfMonth, monthGrid, shiftMonth } from "./month";
  import { weekdayName } from "./rrule";

  let {
    start,
    days,
    now,
    big = false,
    onPick,
  }: {
    /** The days the calendar shows, marked in the grid. */
    start: Date;
    days: number;
    now: Date;
    /** Larger targets, for fingers. */
    big?: boolean;
    onPick: (day: Date) => void;
  } = $props();

  let month = $state(untrack(() => firstOfMonth(start)));
  // The calendar moved on: follow it.
  $effect(() => {
    month = firstOfMonth(start);
  });
  const grid = $derived(monthGrid(month));
  const last = $derived(addDays(start, days - 1));
</script>

<div class="month" class:big>
  <div class="head">
    <strong aria-live="polite">{fmtMonth(month)}</strong>
    <button class="icon-btn" onclick={() => (month = shiftMonth(month, -1))} aria-label={t("month.prev")}><Icon name="left" size={big ? 20 : 16} /></button>
    <button class="icon-btn" onclick={() => (month = shiftMonth(month, 1))} aria-label={t("month.next")}><Icon name="right" size={big ? 20 : 16} /></button>
  </div>
  <div class="grid">
    {#each [0, 1, 2, 3, 4, 5, 6] as d (d)}<span class="wd" aria-hidden="true">{weekdayName(d, "short").replace(".", "").slice(0, 2)}</span>{/each}
    {#each grid as d (d.getTime())}
      {@const today = sameDay(d, now)}
      <button
        class:today
        class:shown={days < 14 && d >= start && d <= last}
        class:first={sameDay(d, start)}
        class:last={sameDay(d, last)}
        class:other={d.getMonth() !== month.getMonth()}
        aria-current={today ? "date" : undefined}
        aria-label={fmtDayMonth(d)}
        onclick={() => onPick(d)}
      ><span>{d.getDate()}</span></button>
    {/each}
  </div>
</div>

<style>
  .head {
    display: flex;
    align-items: center;
    padding-left: 8px;
  }
  .head strong {
    flex: 1;
    font-weight: 600;
  }
  .head .icon-btn {
    width: 32px;
    height: 32px;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(7, minmax(0, 1fr));
    text-align: center;
    font-size: 12.5px;
  }
  .wd {
    color: var(--text-soft);
    font-size: 12px;
    font-weight: 500;
    padding: 6px 0;
  }
  .grid button {
    border: 0;
    background: none;
    padding: 0;
    height: 30px;
    display: grid;
    place-items: center;
    font-variant-numeric: tabular-nums;
  }
  .grid button span {
    width: 30px;
    height: 30px;
    display: grid;
    place-items: center;
    border-radius: 50%;
  }
  .grid button:hover span {
    background: var(--bg-hover);
  }
  .grid .other:not(.shown) {
    color: var(--text-soft);
  }
  .grid .shown {
    background: var(--accent-soft);
    color: var(--on-accent-soft);
  }
  .grid .shown.first {
    border-radius: 15px 0 0 15px;
  }
  .grid .shown.last {
    border-radius: 0 15px 15px 0;
  }
  .grid .shown.first.last {
    border-radius: 15px;
  }
  .grid button.today span {
    background: var(--accent);
    color: var(--on-accent);
    font-weight: 700;
  }
  .big .head strong {
    font-size: 20px;
  }
  .big .head .icon-btn {
    width: 44px;
    height: 44px;
  }
  .big .grid {
    font-size: 16px;
  }
  .big .wd {
    font-size: 13px;
    font-weight: 600;
  }
  .big .grid button,
  .big .grid button span {
    height: 44px;
  }
  .big .grid button span {
    width: 44px;
  }
  .big .grid .shown.first {
    border-radius: 22px 0 0 22px;
  }
  .big .grid .shown.last {
    border-radius: 0 22px 22px 0;
  }
  .big .grid .shown.first.last {
    border-radius: 22px;
  }
</style>
