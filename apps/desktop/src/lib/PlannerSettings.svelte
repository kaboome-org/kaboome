<script lang="ts">
  // How focus time is planned, on all of the user's devices.
  import type { Planner } from "./api";
  import { t } from "./i18n/index.svelte";
  import SettingRow from "./SettingRow.svelte";

  let { value, onChange }: { value: Planner; onChange: (next: Planner) => void } = $props();

  /** What `settings.rs` allows, in steps of the planner's grid. */
  const steps = (from: number, to: number) => Array.from({ length: (to - from) / 15 + 1 }, (_, i) => from + i * 15);
  const label = (min: number) =>
    min === 0 ? t("planner.none") : min < 60 ? t("planner.mins", { n: min }) : t("planner.hours", { h: Math.floor(min / 60), m: String(min % 60).padStart(2, "0") });

  function set(key: keyof Planner, mins: number) {
    const next = { ...value, [key]: mins };
    // The other end moves along rather than refusing the choice.
    if (key === "focus_min_mins") next.focus_max_mins = Math.max(next.focus_max_mins, mins);
    if (key === "focus_max_mins") next.focus_min_mins = Math.min(next.focus_min_mins, mins);
    onChange(next);
  }
</script>

{#snippet choice(key: keyof Planner, title: string, hint: string, from: number, to: number)}
  <SettingRow {title} {hint}>
    <select value={value[key]} onchange={(e) => set(key, Number(e.currentTarget.value))} aria-label={title}>
      {#each steps(from, to) as m (m)}<option value={m}>{label(m)}</option>{/each}
    </select>
  </SettingRow>
{/snippet}

{@render choice("focus_break_mins", t("planner.break"), t("planner.breakHint"), 0, 60)}
{@render choice("focus_min_mins", t("planner.min"), t("planner.minHint"), 15, 120)}
{@render choice("focus_max_mins", t("planner.max"), t("planner.maxHint"), 30, 240)}
{@render choice("free_window_mins", t("planner.window"), t("planner.windowHint"), 15, 120)}
<!-- No switch: it is what keeps a day's focus time adding up (docs/PRINCIPLES.md, 1). -->
<SettingRow title={t("planner.move")} hint={t("planner.moveHint")}><span></span></SettingRow>
<p>{t("planner.sync")}</p>

<style>
  p {
    margin: 12px 0;
    font-size: 13px;
    line-height: 1.45;
    color: var(--text-soft);
  }
</style>
