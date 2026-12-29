<script lang="ts">
  import Icon from "./Icon.svelte";
  import { t } from "./i18n/index.svelte";
  import type { ReviewItem } from "./api";
  import { fmtDayMonth, fmtRange, fmtTime } from "./dates";

  let {
    items,
    onApprove,
    onReject,
    onClose,
  }: {
    items: ReviewItem[];
    onApprove: (keys: string[], allowPlaintext: boolean) => Promise<void>;
    onReject: (keys: string[]) => Promise<void>;
    onClose: () => void;
  } = $props();

  let busy = $state(false);
  let error = $state("");
  /** Keys waiting for the extra plaintext confirmation. */
  let confirmPlain = $state<string[] | null>(null);

  const labels = {
    added: () => t("review.added"),
    modified: () => t("review.modified"),
    deleted: () => t("review.deleted"),
    invalid: () => t("review.invalid"),
  };
  const kinds = { event: () => t("review.kindEvent"), task: () => t("review.kindTask"), block: () => t("review.kindBlock"), state: () => t("review.kindState") };

  async function run(f: () => Promise<void>) {
    busy = true;
    error = "";
    try {
      await f();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  function approve(keys: string[]) {
    const plain = items.filter((i) => keys.includes(i.key) && i.exposes_plaintext).map((i) => i.key);
    if (plain.length && confirmPlain === null) {
      confirmPlain = keys;
      return;
    }
    confirmPlain = null;
    run(() => onApprove(keys, plain.length > 0));
  }

  const valid = $derived(items.filter((i) => i.change !== "invalid").map((i) => i.key));

  /** Position of a time span on a 24 h bar, in percent. */
  function bar(span: [string, string]): { left: number; width: number } {
    const s = new Date(span[0]);
    const e = new Date(span[1]);
    const day0 = new Date(s);
    day0.setHours(0, 0, 0, 0);
    const left = ((s.getTime() - day0.getTime()) / 864e5) * 100;
    const width = Math.max(((e.getTime() - s.getTime()) / 864e5) * 100, 1.5);
    return { left, width: Math.min(width, 100 - left) };
  }
</script>

<div class="backdrop" role="presentation" onclick={onClose}></div>
<div class="drawer" role="dialog" aria-modal="true" aria-labelledby="review-title">
  <header>
    <div>
      <h2 id="review-title">{t("review.title")}</h2>
      <p>{t("review.subtitle")}</p>
    </div>
    <button class="icon-btn" onclick={onClose} aria-label={t("review.close")}><Icon name="close" /></button>
  </header>

  {#if items.length === 0}
    <div class="empty">{t("review.none")}</div>
  {:else}
    <div class="bulk">
      <button class="btn primary" disabled={busy || !valid.length} onclick={() => approve(valid)}>
        {t("review.approveAll", { n: valid.length })}
      </button>
      <button class="btn" disabled={busy} onclick={() => run(() => onReject(items.map((i) => i.key)))}>
        {t("review.rejectAll")}
      </button>
    </div>
  {/if}

  {#if confirmPlain}
    <div class="confirm" role="alertdialog" aria-label={t("review.plainLabel")}>
      <strong>{t("review.plainTitle")}</strong>
      {t("review.plainText")}
      <div class="row">
        <button class="btn" onclick={() => (confirmPlain = null)}>{t("common.cancel")}</button>
        <button class="btn primary danger-bg" onclick={() => approve(confirmPlain!)}>{t("review.yesApprove")}</button>
      </div>
    </div>
  {/if}
  {#if error}<div class="error" role="alert">{error}</div>{/if}

  <div class="list">
    {#each items as item (item.key)}
      <article class="card {item.change}" class:plain={item.exposes_plaintext} aria-label="{labels[item.change]()}: {kinds[item.item_kind]()} „{item.title || t('common.untitledPlain')}“">
        <div class="top">
          <span class="chip kind-{item.change}">{labels[item.change]()}</span>
          <span class="chip">{kinds[item.item_kind]()}</span>
          <strong class="title">{item.title || t("common.untitled")}</strong>
        </div>

        {#if item.suggested_by}
          <p class="from">{t("review.suggestedBy", { who: item.suggested_by })}</p>
        {/if}
        {#if item.error}
          <div class="err">{item.error}</div>
        {/if}

        {#if item.exposes_plaintext}
          <div class="plainwarn">{t("review.plainWarn")}</div>
        {/if}

        {#if item.moves_fixed}
          <div class="plainwarn" role="note">{t("review.movesFixed")}</div>
        {/if}

        {#if item.native}
          <div class="plainwarn">{t(item.native === "decline" ? "review.willDecline" : "review.willDelete")}</div>
        {/if}

        {#if item.time_before || item.time_after}
          <div class="timeline">
            {#if item.time_before}
              {@const b = bar(item.time_before)}
              <div class="track">
                <span class="lbl">{t("review.before")}</span>
                <div class="bar" aria-hidden="true"><i class="old" style="left:{b.left}%; width:{b.width}%"></i></div>
                <span class="tm">{fmtDayMonth(new Date(item.time_before[0]))} {fmtTime(new Date(item.time_before[0]))}</span>
              </div>
            {/if}
            {#if item.time_after}
              {@const a = bar(item.time_after)}
              <div class="track">
                <span class="lbl">{t("review.after")}</span>
                <div class="bar" aria-hidden="true"><i class="new" style="left:{a.left}%; width:{a.width}%"></i></div>
                <span class="tm">{fmtRange(new Date(item.time_after[0]), new Date(item.time_after[1]))}</span>
              </div>
            {/if}
          </div>
        {/if}

        {#if item.fields.length}
          <table>
            <tbody>
              {#each item.fields as f (f.label)}
                <tr>
                  <th>{f.label}</th>
                  <td>
                    {#if f.before}<span class="before">{f.before}</span>{/if}
                    {#if f.before && f.after}<span class="arrow" aria-label={t("review.becomes")}>→</span>{/if}
                    {#if f.after}<span class="after">{f.after}</span>{/if}
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        {/if}

        <div class="row">
          <span class="key">{item.key}</span>
          <button class="btn" disabled={busy} onclick={() => run(() => onReject([item.key]))} aria-label={t("review.rejectLabel", { title: item.title || t("common.untitledPlain") })}>{t("review.reject")}</button>
          {#if item.change !== "invalid"}
            <button class="btn primary" disabled={busy} onclick={() => approve([item.key])} aria-label={t("review.approveLabel", { title: item.title || t("common.untitledPlain") })}>{t("review.approve")}</button>
          {/if}
        </div>
      </article>
    {/each}
  </div>
</div>

<style>
  .from {
    margin: 0;
    font-size: 13px;
    color: var(--text-soft);
    overflow-wrap: anywhere;
  }
  .backdrop {
    position: fixed;
    inset: 0;
    background: var(--scrim);
    z-index: 20;
  }
  .drawer {
    position: fixed;
    z-index: 21;
    top: 0;
    right: 0;
    bottom: 0;
    width: min(560px, 100vw);
    background: var(--surface);
    box-shadow: var(--shadow);
    display: flex;
    flex-direction: column;
    gap: 14px;
    padding: 20px 24px;
    border-radius: 28px 0 0 28px;
    overflow-y: auto;
  }
  header {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
  }
  h2 {
    margin: 0;
    font-size: 22px;
    font-weight: 600;
    letter-spacing: -0.3px;
  }
  header p {
    margin: 4px 0 0;
    color: var(--text-soft);
    font-size: 13px;
  }
  .empty {
    color: var(--text-soft);
    padding: 40px 0;
    text-align: center;
  }
  .bulk,
  .row {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .row .key {
    flex: 1;
    font: 12px ui-monospace, monospace;
    color: var(--text-soft);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .list {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .card {
    border: 1px solid var(--line);
    border-radius: 20px;
    padding: 16px 18px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .card.plain {
    border-color: var(--danger);
  }
  .top {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }
  .title {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .kind-added {
    background: var(--ok-soft);
    color: var(--ok);
  }
  .kind-modified {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .kind-deleted,
  .kind-invalid {
    background: var(--danger-soft);
    color: var(--danger);
  }
  .err,
  .plainwarn {
    color: var(--danger);
    font-size: 13px;
  }
  .plainwarn {
    font-weight: 600;
  }
  .timeline {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .track {
    display: grid;
    grid-template-columns: 56px 1fr auto;
    gap: 8px;
    align-items: center;
    font-size: 12px;
  }
  .lbl,
  .tm {
    color: var(--text-soft);
  }
  .bar {
    position: relative;
    height: 10px;
    background: var(--bg-hover);
    border-radius: 5px;
  }
  .bar i {
    position: absolute;
    top: 0;
    bottom: 0;
    border-radius: 5px;
  }
  .bar .old {
    background: var(--text-soft);
    opacity: 0.5;
  }
  .bar .new {
    background: var(--accent);
  }
  table {
    border-collapse: collapse;
    font-size: 13px;
  }
  th {
    text-align: left;
    color: var(--text-soft);
    font-weight: 400;
    padding: 2px 12px 2px 0;
    vertical-align: top;
    white-space: nowrap;
  }
  td {
    padding: 2px 0;
    user-select: text;
    white-space: pre-wrap;
  }
  .before {
    color: var(--danger);
    text-decoration: line-through;
  }
  .card.added .after,
  .card.modified .after {
    color: var(--ok);
  }
  .arrow {
    color: var(--text-soft);
    margin: 0 6px;
  }
  .confirm {
    background: var(--danger-soft);
    color: var(--danger);
    border-radius: var(--radius);
    padding: 12px 14px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .danger-bg {
    background: var(--danger);
    border-color: var(--danger);
  }
  .error {
    background: var(--danger-soft);
    color: var(--danger);
    border-radius: var(--radius);
    padding: 8px 12px;
  }
</style>
