<script lang="ts">
  // Removing an event that lives at Google/Outlook: an invitation is declined,
  // an own event deleted (and cancelled for anyone invited). Both reach other
  // people, so the button asks once more before anything happens.
  import type { EventDto } from "./api";
  import { t } from "./i18n/index.svelte";

  let { event, busy = false, onRemove }: { event: EventDto; busy?: boolean; onRemove: () => void } = $props();

  let confirming = $state(false);
  const decline = $derived(!!event.invited);
</script>

{#if confirming}
  <div class="confirm" role="alertdialog" aria-label={t(decline ? "details.decline" : "common.delete")}>
    {t(decline ? "details.confirmDecline" : "details.confirmDelete")}
    <div class="actions">
      <button class="btn" onclick={() => (confirming = false)}>{t("common.cancel")}</button>
      <button class="btn primary danger-bg" onclick={onRemove} disabled={busy}>
        {t(decline ? "details.decline" : "common.delete")}
      </button>
    </div>
  </div>
{:else}
  <button class="btn danger" onclick={() => (confirming = true)} disabled={busy}>
    {t(decline ? "details.decline" : "common.delete")}
  </button>
{/if}

<style>
  .confirm {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 10px 12px;
    border-radius: 8px;
    background: var(--danger-soft);
    font-size: 13px;
    flex: 1;
  }
  .danger-bg {
    background: var(--danger);
    border-color: var(--danger);
  }
  .actions {
    display: flex;
    gap: 8px;
    justify-content: flex-end;
  }
</style>
