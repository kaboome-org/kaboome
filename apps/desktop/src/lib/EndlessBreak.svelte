<!-- A break until the year 9999 (#263): says what it does and offers to end it. Never by itself. -->
<script lang="ts">
  import type { CalItem } from "./api";
  import { fmtDayMonth, sameDay } from "./dates";
  import { breakEnd, endlessBreaks } from "./free";
  import { t } from "./i18n/index.svelte";

  let { items, onEnd }: { items: CalItem[]; onEnd: (item: CalItem, end: Date) => Promise<void> } = $props();

  /** Hidden until the next start. */
  let later = $state<string[]>([]);
  let busy = $state(false);
  const item = $derived(endlessBreaks(items).find((i) => !later.includes(i.uid)));

  async function end(i: CalItem) {
    busy = true;
    await onEnd(i, breakEnd(i.start, new Date()));
    busy = false;
  }
</script>

{#if item}
  {const began = $derived(new Date(item.start))}
  <section class="endless" aria-label={t("endless.title", { title: item.title })}>
    <span role="status"><strong>{t("endless.title", { title: item.title })}</strong> {t("endless.why")}</span>
    <button class="btn" onclick={() => (later = [...later, item.uid])} disabled={busy}>{t("endless.later")}</button>
    <button class="btn primary" onclick={() => end(item)} disabled={busy}>
      {sameDay(began, new Date()) ? t("endless.now") : t("endless.then", { day: fmtDayMonth(began) })}
    </button>
  </section>
{/if}

<style>
  .endless {
    flex: none;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 12px;
    margin: 0 12px 12px;
    padding: 10px 10px 10px 18px;
    border-radius: 20px;
    background: var(--accent-soft);
    color: var(--on-accent-soft);
  }
  .endless span {
    flex: 1 1 260px;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .endless strong {
    font-weight: 600;
  }
</style>
