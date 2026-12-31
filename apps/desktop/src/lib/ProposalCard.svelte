<script lang="ts">
  // What an answer of the assistant proposed, to be decided right there (#169). Only a
  // click decides, and it goes the same way as in the review (App: `approveChanges`).
  // Titles and values may come from other people: text, no Markdown and no links.
  import type { ReviewItem } from "./api";
  import { t, tn } from "./i18n/index.svelte";
  import Icon from "./Icon.svelte";
  import { decidable, details, rowsOf, type Outcome, type Own } from "./proposals";
  import ReviewWarnings from "./ReviewWarnings.svelte";

  let {
    proposed,
    pending,
    onApprove,
    onReject,
    onReview,
  }: {
    proposed: Own[];
    /** Everything that waits in the review. */
    pending: ReviewItem[];
    /** Whether it was done: the user may have said no to a question. */
    onApprove: (items: ReviewItem[]) => Promise<boolean>;
    onReject: (items: ReviewItem[]) => Promise<boolean>;
    onReview: () => void;
  } = $props();

  let outcomes = $state<Record<string, Outcome>>({});
  let seen = $state<Record<string, string>>({});
  let busy = $state(false);
  let error = $state("");
  let card = $state<HTMLElement>();

  $effect(() => {
    for (const p of proposed) {
      const item = pending.find((i) => i.key === p.key);
      if (item && seen[p.key] !== item.title) seen[p.key] = item.title;
    }
  });

  const rows = $derived(rowsOf(proposed, pending, outcomes, seen));
  const open = $derived(rows.filter((r) => r.state === "open"));
  const all = $derived(decidable(rows));
  const others = $derived(pending.filter((i) => !proposed.some((p) => p.key === i.key)).length);
  /** Known only by their number: a chat opened after they were decided. */
  const unknown = $derived(proposed.length - rows.length);

  const kinds = { event: "review.kindEvent", task: "review.kindTask", block: "review.kindBlock", state: "review.kindState" } as const;
  const changes = { added: "review.added", modified: "review.modified", deleted: "review.deleted", invalid: "review.invalid" } as const;
  const name = (title: string) => title || t("common.untitledPlain");

  async function decide(outcome: Outcome, items: ReviewItem[]) {
    if (busy || !items.length) return;
    busy = true;
    error = "";
    try {
      if (!(await (outcome === "approved" ? onApprove : onReject)(items))) return;
      for (const i of items) outcomes[i.key] = outcome;
      // The button that had the focus is gone.
      card?.focus();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }
</script>

{#if rows.length || unknown}
  <section class="proposals" aria-label={t("chat.card.title")} tabindex="-1" bind:this={card}>
    <strong class="head">{t("chat.card.title")}</strong>
    {#each rows as r (r.key)}
      {#if r.state === "open"}
        {const d = $derived(details(r.item))}
        <article aria-label="{t(changes[r.item.change])}: {name(r.item.title)}">
          <div class="top">
            <span class="chip kind-{r.item.change}">{t(changes[r.item.change])}</span>
            <span class="kind">{t(kinds[r.item.item_kind])}</span>
          </div>
          <strong class="title">{name(r.item.title)}</strong>
          {#if r.foreign}<div class="edited" role="note">{t(r.foreign === "edited" ? "chat.card.edited" : "chat.card.waited")}</div>{/if}
          <ReviewWarnings item={r.item} />
          {#if d.fields.length}
            <dl>
              {#each d.fields as f (f.label)}
                <dt>{f.label}</dt>
                <dd>
                  {#if f.before}<span class="before">{f.before}</span>{/if}
                  {#if f.before && f.after}<span aria-label={t("review.becomes")}> → </span>{/if}
                  {#if f.after}<span>{f.after}</span>{/if}
                </dd>
              {/each}
            </dl>
          {/if}
          {#if d.more}<button class="link" onclick={onReview}>{tn("chat.card.fields", d.more)}</button>{/if}
          <div class="row">
            <button class="btn" disabled={busy} onclick={() => decide("rejected", [r.item])} aria-label={t("review.rejectLabel", { title: name(r.item.title) })}>{t("review.reject")}</button>
            {#if r.item.change !== "invalid"}
              <button class="btn primary" disabled={busy} onclick={() => decide("approved", [r.item])} aria-label={t("review.approveLabel", { title: name(r.item.title) })}>{t("review.approve")}</button>
            {/if}
          </div>
        </article>
      {:else}
        <div class={["done", { yes: r.state === "approved" }]}>
          <Icon name={r.state === "approved" ? "check" : "close"} size={14} stroke={2.4} />
          <span class="what">{name(r.title)}</span>
          <span class="state">{t(r.state === "approved" ? "chat.card.approved" : r.state === "rejected" ? "chat.card.rejected" : "chat.card.gone")}</span>
        </div>
      {/if}
    {/each}
    {#if unknown}<p class="note">{tn("chat.card.unknown", unknown)}</p>{/if}
    {#if error}<div class="error" role="alert">{error}</div>{/if}
    {#if all.reject.length > 1}
      <div class="row all">
        <button class="btn" disabled={busy} onclick={() => decide("rejected", all.reject)}>{t("review.rejectAll")}</button>
        {#if all.approve.length}<button class="btn primary" disabled={busy} onclick={() => decide("approved", all.approve)}>{t("chat.card.approveAll", { n: all.approve.length })}</button>{/if}
      </div>
    {/if}
    {#if open.length || others}
      <div class="foot">
        {#if others}<span class="note">{tn("chat.card.others", others)}</span>{/if}
        <button class="btn text" onclick={onReview}>{t("chat.card.open")}</button>
      </div>
    {/if}
  </section>
{/if}

<style>
  .proposals {
    align-self: stretch;
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 14px 16px;
    border: 1px solid var(--line);
    border-radius: 20px;
    background: var(--surface);
    outline: none;
  }
  .head {
    font-weight: 600;
  }
  article {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding-top: 10px;
    border-top: 1px solid var(--line);
    user-select: text;
  }
  .top {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .kind {
    font-size: 12.5px;
    color: var(--text-soft);
  }
  .title {
    font-weight: 600;
    overflow-wrap: anywhere;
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
  .edited {
    font-size: 13px;
    font-weight: 600;
    color: var(--warn);
  }
  dl {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: 2px 12px;
    margin: 0;
    font-size: 13px;
    line-height: 1.45;
  }
  dt {
    color: var(--text-soft);
  }
  dd {
    margin: 0;
    white-space: pre-line;
    overflow-wrap: anywhere;
    max-height: 8.7em;
    overflow-y: auto;
  }
  .before {
    color: var(--text-soft);
    text-decoration: line-through;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 8px;
  }
  .all {
    padding-top: 10px;
    border-top: 1px solid var(--line);
  }
  .done {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 13.5px;
    color: var(--text-soft);
  }
  .done.yes {
    color: var(--ok);
  }
  .what {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .state {
    flex: none;
    font-weight: 600;
  }
  .foot {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 4px 8px;
  }
  .note {
    margin: 0;
    font-size: 12.5px;
    color: var(--text-soft);
  }
  .link {
    align-self: flex-start;
    border: 0;
    background: none;
    padding: 0;
    font-size: 13px;
    color: var(--accent);
    text-decoration: underline;
  }
  .error {
    background: var(--danger-soft);
    color: var(--danger);
    border-radius: var(--radius);
    padding: 8px 12px;
    font-size: 13px;
  }
</style>
