<script lang="ts">
  // What to know before a change is approved. The same in the review and in the chat,
  // so that neither can leave one out.
  import { t } from "./i18n/index.svelte";
  import type { ReviewItem } from "./api";
  import { visible } from "./proposals";

  let { item }: { item: ReviewItem } = $props();
</script>

{#if item.suggested_by}
  <p class="from">{t("review.suggestedBy", { who: item.suggested_by })}</p>
{/if}
{#if item.error}
  <div class="warn">{item.error}</div>
{/if}
{#if !visible(item)}
  <div class="warn strong" role="note">{t("review.noDiff")}</div>
{/if}
{#if item.gone}
  <div class="warn strong" role="note">{t(item.gone === "stays" ? "review.staysDeleted" : item.item_kind === "event" ? "review.comesBackEvent" : "review.comesBack")}</div>
{/if}
{#if item.exposes_plaintext}
  <div class="warn strong">{t("review.plainWarn")}</div>
{/if}
{#if item.moves_fixed}
  <div class="warn strong" role="note">{t("review.movesFixed")}</div>
{/if}
{#if item.native}
  <div class="warn strong">{t(item.native === "decline" ? "review.willDecline" : "review.willDelete")}</div>
{/if}

<style>
  .from {
    margin: 0;
    font-size: 13px;
    color: var(--text-soft);
    overflow-wrap: anywhere;
  }
  .warn {
    color: var(--danger);
    font-size: 13px;
    overflow-wrap: anywhere;
  }
  .strong {
    font-weight: 600;
  }
</style>
