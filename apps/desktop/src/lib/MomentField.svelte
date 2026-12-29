<script lang="ts">
  // One point in time (`YYYY-MM-DDTHH:MM`, or empty): day and time as buttons,
  // the picker opens below them.
  import DatePanel from "./DatePanel.svelte";
  import { fmtDayMonth, fromDateInput } from "./dates";
  import { t } from "./i18n/index.svelte";
  import Icon from "./Icon.svelte";
  import TimePanel from "./TimePanel.svelte";
  import { dateOf, timeOf } from "./when";

  let {
    value,
    label,
    empty = "",
    time = "09:00",
    min = "",
    onChange,
  }: {
    value: string;
    /** For screen readers: what the moment is. */
    label: string;
    /** Shown without a value; a value can be removed only if this is given. */
    empty?: string;
    /** The time a day gets when it is picked first. */
    time?: string;
    min?: string;
    onChange: (next: string) => void;
  } = $props();

  let open = $state<"day" | "time" | null>(null);
  const toggle = (k: typeof open) => (open = open === k ? null : k);
  const day = $derived.by(() => {
    if (!value) return empty || t("when.choose");
    const d = fromDateInput(dateOf(value));
    return fmtDayMonth(d) + (d.getFullYear() === new Date().getFullYear() ? "" : ` ${d.getFullYear()}`);
  });
  function pick(next: string, stay = false) {
    if (!stay) open = null;
    onChange(next);
  }
</script>

<div class="moment">
  <div class="fields" role="group" aria-label={label}>
    <button type="button" class="field day" class:open={open === "day"} class:none={!value} aria-expanded={open === "day"} onclick={() => toggle("day")} aria-label={`${label}: ${day}`}>{day}</button>
    {#if value}
      <button type="button" class="field" class:open={open === "time"} aria-expanded={open === "time"} onclick={() => toggle("time")} aria-label={`${label}: ${timeOf(value)}`}>{timeOf(value)}</button>
      {#if empty}<button type="button" class="icon-btn" onclick={() => pick("")} aria-label={t("when.remove", { what: label })}><Icon name="close" size={16} /></button>{/if}
    {/if}
  </div>
  {#if open === "day"}
    <DatePanel value={dateOf(value)} {min} onPick={(d) => pick(`${d}T${value ? timeOf(value) : time}`)} />
  {:else if open === "time"}
    <TimePanel value={timeOf(value)} onPick={(x, stay) => pick(`${dateOf(value)}T${x}`, stay)} />
  {/if}
</div>

<style>
  .moment {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 0;
  }
  .fields {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .day {
    min-width: 150px;
  }
  .none {
    color: var(--text-soft);
  }
</style>
