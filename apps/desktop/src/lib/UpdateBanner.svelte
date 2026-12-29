<!-- A new version: a quiet banner with the notes, and the dialog about Android's permission. -->
<script lang="ts">
  import { t } from "./i18n/index.svelte";
  import { cancelPermission, dismissUpdate, installUpdate, openInstallSettings, plainNotes, updates } from "./updates.svelte";

  const offer = $derived(updates.status?.offer ?? null);
  const loading = $derived(updates.percent !== null && updates.percent < 100);
</script>

{#if offer}
  <section class="update" aria-label={t("update.available", { version: offer.version })}>
    <strong role="status">{t("update.available", { version: offer.version })}</strong>
    <span class="picks">
      <button class="btn small primary" onclick={() => installUpdate(offer.version)} disabled={loading} aria-busy={loading}>
        {loading ? t("update.downloading", { percent: updates.percent ?? 0 }) : t("update.install")}
      </button>
      <button class="btn small" onclick={() => dismissUpdate(offer.version, false)} disabled={loading}>{t("update.later")}</button>
      <button class="btn small" onclick={() => dismissUpdate(offer.version, true)} disabled={loading}>{t("update.skip")}</button>
    </span>
    {#if updates.percent === 100}<p role="status">{t("update.confirm")}</p>{/if}
    {#if updates.error}<p class="error" role="alert">{updates.error}</p>{/if}
    {#if offer.notes.trim()}
      <details>
        <summary>{t("update.notes")}</summary>
        <div class="notes">{plainNotes(offer.notes)}</div>
      </details>
    {/if}
  </section>
{/if}

{#if updates.asking}
  <div class="backdrop" role="presentation" onclick={cancelPermission}></div>
  <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="update-permission">
    <h2 id="update-permission">{t("update.permissionTitle")}</h2>
    <p>{t("update.permissionBody")}</p>
    <ol>
      <li>{t("update.permissionStep1")}</li>
      <li>{t("update.permissionStep2")}</li>
      <li>{t("update.permissionStep3")}</li>
    </ol>
    <div class="row">
      <button class="btn" onclick={cancelPermission}>{t("common.cancel")}</button>
      <!-- svelte-ignore a11y_autofocus -->
      <button class="btn primary" autofocus onclick={openInstallSettings}>{t("update.openSettings")}</button>
    </div>
  </div>
{/if}

<style>
  .update {
    flex: none;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 12px;
    padding: 8px 12px;
    font-size: 13px;
    border-bottom: 1px solid var(--line);
  }
  .picks,
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .btn.small {
    padding: 4px 12px;
    font-size: 12px;
  }
  .update p,
  details {
    flex-basis: 100%;
    margin: 0;
  }
  .error {
    color: var(--danger);
  }
  .notes {
    max-height: 40vh;
    overflow-y: auto;
    margin-top: 6px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    color: var(--text-soft);
  }
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 20;
    background: var(--bg);
    opacity: 0.7;
  }
  .dialog {
    position: fixed;
    z-index: 21;
    top: 50%;
    left: 50%;
    transform: translate(-50%, -50%);
    width: min(520px, calc(100vw - 32px));
    max-height: calc(100vh - 48px);
    overflow-y: auto;
    background: var(--surface);
    border-radius: var(--radius);
    box-shadow: var(--shadow);
    padding: 20px 24px;
  }
  h2 {
    margin: 0 0 8px;
    font-size: 20px;
    font-weight: 500;
  }
  .dialog p,
  li {
    color: var(--text-soft);
  }
  li {
    margin-bottom: 6px;
  }
  .row {
    justify-content: flex-end;
    margin-top: 12px;
  }
</style>
