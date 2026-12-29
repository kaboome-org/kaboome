<script lang="ts">
  // How focus time is planned, on all of the user's devices. Only shown for now:
  // released versions do not read these settings yet (see ARCHITECTURE.md).
  import type { Planner } from "./api";
  import { t } from "./i18n/index.svelte";
  import SettingRow from "./SettingRow.svelte";

  let { value }: { value: Planner } = $props();

  const label = (min: number) =>
    min === 0 ? t("planner.none") : min < 60 ? t("planner.mins", { n: min }) : t("planner.hours", { h: Math.floor(min / 60), m: String(min % 60).padStart(2, "0") });
</script>

<SettingRow title={t("planner.break")} hint={t("planner.breakHint")}>{label(value.focus_break_mins)}</SettingRow>
<SettingRow title={t("planner.min")} hint={t("planner.minHint")}>{label(value.focus_min_mins)}</SettingRow>
<SettingRow title={t("planner.max")} hint={t("planner.maxHint")}>{label(value.focus_max_mins)}</SettingRow>
<SettingRow title={t("planner.window")} hint={t("planner.windowHint")}>{label(value.free_window_mins)}</SettingRow>
<!-- No switch: it is what keeps a day's focus time adding up (docs/PRINCIPLES.md, 1). -->
<SettingRow title={t("planner.move")} hint={t("planner.moveHint")}><span></span></SettingRow>
<p>{t("planner.later")}</p>

<style>
  p {
    margin: 12px 0;
    font-size: 13px;
    line-height: 1.45;
    color: var(--text-soft);
  }
</style>
