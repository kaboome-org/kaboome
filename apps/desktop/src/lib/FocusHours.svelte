<script lang="ts" module>
  import type { FocusHours } from "./api";
  export const USUAL: FocusHours = { days: [0, 1, 2, 3, 4], from: "09:00", to: "17:00" };
</script>

<script lang="ts">
  // When focus time may be planned: whenever there is room (the default), or only
  // within hours the user sets.
  import { t } from "./i18n/index.svelte";
  import { weekdayName } from "./rrule";
  import TimePanel from "./TimePanel.svelte";

  let { value, onChange }: { value: FocusHours | null; onChange: (next: FocusHours | null) => void } = $props();

  let open = $state<"from" | "to" | null>(null);
  /** What was set before is still there after a look at the other choice. */
  let last = $state<FocusHours>(USUAL);
  $effect(() => {
    if (value) last = value;
  });

  /** The last choice would have crossed midnight. */
  let night = $state(false);
  /** Set by a later version: shown as it is. */
  const overnight = $derived(!!value && value.to < value.from);

  function toggle(day: number) {
    if (!value) return;
    const days = value.days.includes(day) ? value.days.filter((d) => d !== day) : [...value.days, day].sort();
    // Without any day there would be no focus time at all.
    if (days.length) onChange({ ...value, days });
  }
  /** `stay`: typed in the exact field, which remains open. */
  function pick(time: string, stay = false) {
    if (!value || !open) return;
    const next = { ...value, [open]: open === "to" && time === "00:00" ? "24:00" : time };
    if (!stay) open = null;
    // The other end moves along: hours over midnight cannot be set yet, because
    // released versions cannot read them (see `State::adds_night_hours`).
    night = next.from > next.to;
    if (next.from >= next.to) {
      const hour = (h: number) => `${String(Math.max(0, Math.min(24, h))).padStart(2, "0")}:00`;
      if (next.from === value.from) next.from = hour(Number(next.to.slice(0, 2)) - 1);
      else next.to = hour(Number(next.from.slice(0, 2)) + 2);
      if (next.from >= next.to) return;
    }
    onChange(next);
  }
</script>

<div class="hours">
  <div class="segmented" role="radiogroup" aria-label={t("hours.title")}>
    <button type="button" role="radio" aria-checked={!value} class:on={!value} onclick={() => ((open = null), onChange(null))}>{t("hours.any")}</button>
    <button type="button" role="radio" aria-checked={!!value} class:on={!!value} onclick={() => !value && onChange(last)}>{t("hours.fixed")}</button>
  </div>
  {#if value}
    <div class="days" role="group" aria-label={t("hours.days")}>
      {#each [0, 1, 2, 3, 4, 5, 6] as d (d)}
        <button type="button" class="option" class:on={value.days.includes(d)} aria-pressed={value.days.includes(d)} aria-label={weekdayName(d)} onclick={() => toggle(d)}>{weekdayName(d, "short").replace(".", "").slice(0, 2)}</button>
      {/each}
    </div>
    <div class="times">
      <button type="button" class="field" class:open={open === "from"} aria-expanded={open === "from"} onclick={() => (open = open === "from" ? null : "from")} aria-label={t("when.from", { time: value.from })}>{value.from}</button>
      <span>{t("task.to")}</span>
      <button type="button" class="field" class:open={open === "to"} aria-expanded={open === "to"} onclick={() => (open = open === "to" ? null : "to")} aria-label={t("when.to", { time: value.to }) + (overnight ? `, ${t("hours.nextDay")}` : "")}>{value.to}{#if overnight}<small>{t("hours.nextDay")}</small>{/if}</button>
    </div>
    {#if open}{#key open}<!-- A time field knows no 24:00. --><TimePanel value={value[open] === "24:00" ? "00:00" : value[open]} onPick={pick} />{/key}{/if}
  {/if}
  <p>{t(value ? "hours.fixedHint" : "hours.anyHint")}</p>
  <p role="status">{#if overnight}{t("hours.overnightHint")}{:else if value && night}{t("hours.notOvernight")}{/if}</p>
</div>

<style>
  .hours {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .days {
    display: flex;
    gap: 6px;
  }
  .days .option {
    flex: 1;
    min-height: 48px;
    padding: 0;
  }
  .times {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .times .field {
    flex: 1;
    min-height: 52px;
    text-align: center;
    font-weight: 600;
  }
  .times small {
    display: block;
    font-size: 12px;
    font-weight: 400;
    color: var(--text-soft);
  }
  p {
    margin: 0;
    font-size: 13px;
    line-height: 1.45;
    color: var(--text-soft);
  }
</style>
