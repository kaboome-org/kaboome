<script lang="ts">
  // The week in review: work done, and focus time that passed unused.
  import { api, type CalItem } from "./api";
  import { addDays, fmtDayMonth, fmtMinutes, fmtRange, isoWeek, startOfWeek } from "./dates";
  import Dialog from "./Dialog.svelte";
  import { t } from "./i18n/index.svelte";
  import Icon from "./Icon.svelte";
  import { reviewOf } from "./review";

  let {
    version,
    onFollowUp,
    onError,
    onClose,
  }: {
    /** Changes whenever the calendar did: read it again. */
    version: unknown;
    /** "What did you work on then?" for focus time that passed. */
    onFollowUp: (item: CalItem, anchor: DOMRect) => void;
    onError: (message: string) => void;
    onClose: () => void;
  } = $props();

  const now = new Date();
  const thisWeek = startOfWeek(now);
  let week = $state(thisWeek);
  let items = $state<CalItem[]>([]);
  let loaded = $state(false);
  $effect(() => {
    void version;
    const from = week;
    api.calendar(from, addDays(from, 7)).then(
      (next) => {
        if (from !== week) return;
        items = next;
        loaded = true;
      },
      (e) => onError(String(e)),
    );
  });
  const r = $derived(reviewOf(items, week, addDays(week, 7), now));
  const total = $derived(r.workedMin + r.missedMin);
  const text = $derived(total ? t("week.summary", { worked: fmtMinutes(r.workedMin), missed: fmtMinutes(r.missedMin) }) : t("week.nothing"));
  function go(n: number) {
    loaded = false;
    week = addDays(week, 7 * n);
  }
</script>

{#snippet footer()}<button class="btn primary" onclick={onClose}>{t("common.done")}</button>{/snippet}

<Dialog label={t("week.title")} title={t("week.title")} width={560} {onClose} {footer}>
  <div class="nav">
    <button class="icon-btn" onclick={() => go(-1)} aria-label={t("week.prev")}><Icon name="left" /></button>
    <span aria-live="polite"><strong>{t("side.week", { n: isoWeek(week) })}</strong> {fmtDayMonth(week)} – {fmtDayMonth(addDays(week, 6))}</span>
    <button class="icon-btn" onclick={() => go(1)} disabled={week >= thisWeek} aria-label={t("week.next")}><Icon name="right" /></button>
  </div>
  {#if loaded}
    <p>{text}</p>
    {#if total}<div class="bar" aria-hidden="true"><div style="width: {(r.workedMin / total) * 100}%"></div></div>{/if}
    {#if r.worked.length}
      <section>
        <h3>{t("week.worked")}</h3>
        {#each r.worked as w (w.title)}<div class="row"><span class="ok"><Icon name="check" size={18} stroke={2.4} /></span><span class="name">{w.title}</span><span class="soft">{fmtMinutes(w.min)}</span></div>{/each}
      </section>
    {/if}
    {#if r.missed.length}
      <section>
        <h3>{t("week.missed")}</h3>
        {#each r.missed as m (m.uid)}
          <div class="row"><span class="name">{fmtRange(new Date(m.start), new Date(m.end))}</span><button class="option" onclick={(e) => onFollowUp(m, e.currentTarget.getBoundingClientRect())}>{t("week.followUp")}</button></div>
        {/each}
      </section>
    {/if}
  {/if}
</Dialog>

<style>
  .nav {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 0 -8px;
  }
  .nav span {
    flex: 1;
    text-align: center;
    color: var(--text-soft);
  }
  .nav strong {
    color: var(--text);
    margin-right: 6px;
  }
  .nav button:disabled {
    opacity: 0.35;
  }
  p {
    margin: 0;
    font-size: 15px;
  }
  .bar {
    height: 12px;
    flex: none;
    border-radius: 6px;
    background: var(--bg-hover);
    overflow: hidden;
  }
  .bar div {
    height: 100%;
    border-radius: 6px;
    background: var(--accent);
  }
  h3 {
    margin: 0 0 2px;
    font-size: 13px;
    font-weight: 600;
    color: var(--text-soft);
  }
  .row {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 48px;
    border-bottom: 1px solid var(--line);
  }
  .name {
    flex: 1;
    min-width: 0;
    font-weight: 500;
    overflow-wrap: anywhere;
  }
  .ok {
    color: var(--accent);
  }
  .soft {
    color: var(--text-soft);
  }
</style>
