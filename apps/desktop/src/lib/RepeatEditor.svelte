<script lang="ts">
  // A repetition of one's own: how often, on which days, until when, with the
  // rule in words and the first dates it gives.
  import DatePanel from "./DatePanel.svelte";
  import { fmtDayMonth, fromDateInput, toDateInput } from "./dates";
  import { t, tn } from "./i18n/index.svelte";
  import Icon from "./Icon.svelte";
  import { describeForm, firstDays, monthlyLabel, weekOfMonth, weekdayName, type Freq, type RuleForm } from "./rrule";

  let { form, start, onChange }: { form: RuleForm; start: Date; onChange: (next: RuleForm) => void } = $props();

  const FREQS: Freq[] = ["DAILY", "WEEKLY", "MONTHLY", "YEARLY"];
  const ENDS = [["never", "rrule.never"], ["until", "rrule.onDate"], ["count", "rrule.after"]] as const;
  let picking = $state(false);
  const set = (patch: Partial<RuleForm>) => onChange({ ...form, ...patch });
  const months = $derived([
    "day" as const,
    ...(weekOfMonth(start).nth <= 4 ? (["nth"] as const) : []),
    ...(weekOfMonth(start).last ? (["last"] as const) : []),
  ]);
  const full = (d: Date) => `${fmtDayMonth(d)} ${d.getFullYear()}`;
  const next = $derived(firstDays(form, start, 3).map(full).join(", "));

  function toggleDay(d: number) {
    const on = form.byDay.includes(d) ? form.byDay.filter((x) => x !== d) : [...form.byDay, d];
    // One day has to stay.
    if (on.length) set({ byDay: on });
  }
</script>

{#snippet stepper(value: number, min: number, max: number, label: string, change: (n: number) => void)}
  <div class="stepper">
    <button type="button" class="icon-btn" disabled={value <= min} onclick={() => change(value - 1)} aria-label={t("rrule.less", { what: label })}><Icon name="minus" size={18} /></button>
    <input type="number" {min} {max} {value} aria-label={label} onchange={(e) => change(Math.max(min, Math.min(max, Math.floor(Number(e.currentTarget.value)) || min)))} />
    <button type="button" class="icon-btn" disabled={value >= max} onclick={() => change(value + 1)} aria-label={t("rrule.more", { what: label })}><Icon name="plus" size={18} /></button>
  </div>
{/snippet}

<section>
  <h3>{t("rrule.every")}</h3>
  <div class="line">
    {@render stepper(form.interval, 1, 99, t("rrule.interval"), (interval) => set({ interval }))}
    <div class="segmented" role="radiogroup" aria-label={t("rrule.unit")}>
      {#each FREQS as f (f)}
        <button type="button" role="radio" aria-checked={form.freq === f} class={{ on: form.freq === f }} onclick={() => set({ freq: f })}>{tn(`rrule.unit.${f}`, form.interval)}</button>
      {/each}
    </div>
  </div>
</section>

{#if form.freq === "WEEKLY"}
  <section>
    <h3>{t("rrule.repeatOn")}</h3>
    <div class="days" role="group" aria-label={t("rrule.repeatOn")}>
      {#each [0, 1, 2, 3, 4, 5, 6] as d (d)}
        <button type="button" class={["option", { on: form.byDay.includes(d) }]} aria-pressed={form.byDay.includes(d)} aria-label={weekdayName(d)} onclick={() => toggleDay(d)}>{weekdayName(d, "short").replace(".", "").slice(0, 2)}</button>
      {/each}
    </div>
  </section>
{:else if form.freq === "MONTHLY"}
  <section>
    <h3>{t("rrule.monthlyKind")}</h3>
    <div class="line" role="radiogroup" aria-label={t("rrule.monthlyKind")}>
      {#each months as m (m)}
        <button type="button" role="radio" class={["option", { on: form.monthly === m }]} aria-checked={form.monthly === m} onclick={() => set({ monthly: m })}>{monthlyLabel(m, start)}</button>
      {/each}
    </div>
  </section>
{/if}

<section>
  <h3>{t("rrule.ends")}</h3>
  <div class="segmented" role="radiogroup" aria-label={t("rrule.ends")}>
    {#each ENDS as [id, label] (id)}
      <button type="button" role="radio" aria-checked={form.end === id} class={{ on: form.end === id }} onclick={() => set({ end: id })}>{t(label)}</button>
    {/each}
  </div>
  {#if form.end === "until"}
    <button type="button" class={["field", { open: picking }]} aria-expanded={picking} onclick={() => (picking = !picking)} aria-label={`${t("rrule.endDate")}: ${full(fromDateInput(form.until))}`}>{full(fromDateInput(form.until))}</button>
    {#if picking}<DatePanel value={form.until} min={toDateInput(start)} onPick={(until) => { picking = false; set({ until }); }} />{/if}
  {:else if form.end === "count"}
    <div class="line">
      {@render stepper(form.count, 1, 999, t("rrule.count"), (count) => set({ count }))}
      <span class="soft">{tn("rrule.occurrences", form.count)}</span>
    </div>
  {/if}
</section>

<div class="summary" aria-live="polite">
  <strong>{describeForm(form, start)}</strong>
  <span>{t("rrule.first3", { days: next })}</span>
</div>

<style>
  section {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  h3 {
    margin: 0;
    font-size: 14px;
    font-weight: 600;
    color: var(--text-soft);
  }
  .line {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px;
  }
  .line .segmented {
    flex: 1 1 260px;
  }
  .segmented > button {
    padding: 0 8px;
  }
  .days {
    display: flex;
    gap: 6px;
  }
  .days .option {
    flex: 1;
    padding: 0;
    min-height: 44px;
  }
  .stepper {
    display: flex;
    align-items: center;
    background: var(--bg-hover);
    border-radius: 22px;
  }
  .stepper input {
    width: 52px;
    padding: 0;
    height: 44px;
    text-align: center;
    font-size: 16px;
    font-weight: 600;
    appearance: textfield;
    -moz-appearance: textfield;
  }
  .stepper input::-webkit-inner-spin-button {
    display: none;
  }
  .stepper button:disabled {
    opacity: 0.4;
  }
  .soft {
    color: var(--text-soft);
  }
  .summary {
    background: var(--bg-hover);
    border-radius: 16px;
    padding: 14px 18px;
    line-height: 1.5;
  }
  .summary strong {
    display: block;
    font-weight: 600;
    font-size: 15px;
  }
  .summary span {
    font-size: 13px;
    color: var(--text-soft);
  }
</style>
