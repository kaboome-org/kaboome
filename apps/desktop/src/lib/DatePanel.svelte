<script lang="ts">
  // A month to pick one day from, inside a form.
  import { untrack } from "svelte";
  import { fmtDayMonth, fmtMonth, fromDateInput, sameDay, toDateInput } from "./dates";
  import { t } from "./i18n/index.svelte";
  import Icon from "./Icon.svelte";
  import { firstOfMonth, monthGrid, shiftMonth } from "./month";
  import { weekdayName } from "./rrule";

  let { value, min = "", onPick }: { value: string; min?: string; onPick: (day: string) => void } = $props();

  let month = $state(untrack(() => firstOfMonth(value ? fromDateInput(value) : new Date())));
  const today = new Date();
  /** Five weeks where they are enough. */
  const grid = $derived.by(() => {
    const all = monthGrid(month);
    return all[35].getMonth() === month.getMonth() ? all : all.slice(0, 35);
  });
</script>

<div class="panel" role="group" aria-label={t("when.pickDate")}>
  <div class="head">
    <strong aria-live="polite">{fmtMonth(month)}</strong>
    <button type="button" class="icon-btn" onclick={() => (month = shiftMonth(month, -1))} aria-label={t("month.prev")}><Icon name="left" size={18} /></button>
    <button type="button" class="icon-btn" onclick={() => (month = shiftMonth(month, 1))} aria-label={t("month.next")}><Icon name="right" size={18} /></button>
  </div>
  <div class="grid">
    {#each [0, 1, 2, 3, 4, 5, 6] as d (d)}<span aria-hidden="true">{weekdayName(d, "short").replace(".", "").slice(0, 2)}</span>{/each}
    {#each grid as d (d.getTime())}
      {@const key = toDateInput(d)}
      <button
        type="button"
        class:on={key === value}
        class:today={sameDay(d, today)}
        class:other={d.getMonth() !== month.getMonth()}
        disabled={!!min && key < min}
        aria-pressed={key === value}
        aria-label={`${fmtDayMonth(d)} ${d.getFullYear()}`}
        onclick={() => onPick(key)}
      >{d.getDate()}</button>
    {/each}
  </div>
</div>

<style>
  .panel {
    border: 1px solid var(--line);
    border-radius: 18px;
    padding: 8px;
  }
  .head {
    display: flex;
    align-items: center;
    padding-left: 10px;
  }
  .head strong {
    flex: 1;
    font-weight: 600;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(7, minmax(0, 1fr));
    justify-items: center;
  }
  .grid span {
    font-size: 12px;
    font-weight: 600;
    color: var(--text-soft);
    padding: 4px 0;
  }
  .grid button {
    width: 36px;
    height: 36px;
    border: 0;
    border-radius: 50%;
    background: none;
    padding: 0;
    font-weight: 500;
    font-variant-numeric: tabular-nums;
  }
  .grid button:hover {
    background: var(--bg-hover);
  }
  .grid .other {
    color: var(--text-soft);
  }
  .grid .today {
    box-shadow: inset 0 0 0 1.5px var(--accent);
    color: var(--accent);
  }
  .grid .on {
    background: var(--accent);
    color: var(--on-accent);
    font-weight: 600;
  }
  .grid button:disabled {
    opacity: 0.4;
    cursor: default;
  }
  @media (max-width: 760px) {
    .grid button {
      width: 44px;
      height: 44px;
    }
  }
</style>
