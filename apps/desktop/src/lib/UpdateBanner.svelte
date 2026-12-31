<!-- A new version. Android: a quiet banner with the notes, and the dialog about the permission. Desktop: the notes, on request. -->
<script lang="ts">
  import Dialog from "./Dialog.svelte";
  import { t } from "./i18n/index.svelte";
  import { versionUrl } from "./version";
  import { cancelPermission, dismissUpdate, installUpdate, openInstallSettings, plainNotes, updates } from "./updates.svelte";

  let { openPage }: { openPage: (url: string) => void } = $props();

  const offer = $derived(updates.status?.way === "install" ? updates.status.offer : null);
  const newer = $derived(updates.status?.newer ?? null);
  const loading = $derived(updates.percent !== null && updates.percent < 100);
</script>

{#if offer}
  <section class="update" aria-label={t("update.available", { version: offer.version })}>
    <strong role="status">{t("update.available", { version: offer.version })}</strong>
    <span class="picks">
      <button class="btn primary" onclick={() => installUpdate(offer.version)} disabled={loading} aria-busy={loading}>
        {loading ? t("update.downloading", { percent: updates.percent ?? 0 }) : t(updates.refused ? "update.retry" : "update.install")}
      </button>
      <button class="btn text" onclick={() => dismissUpdate(offer.version, false)} disabled={loading}>{t("update.later")}</button>
      <button class="btn text" onclick={() => dismissUpdate(offer.version, true)} disabled={loading}>{t("update.skip")}</button>
    </span>
    {#if updates.percent === 100}<p role="status">{t("update.confirm")}</p>{/if}
    {#if updates.refused}
      <p role="alert">{t(updates.refused === "blocked" ? "update.blocked" : "update.cancelled")}</p>
      <details open={updates.refused === "blocked"}>
        <summary>{t("update.blockedHelp")}</summary>
        <div class="help">
          <p>{t("update.blockedWhy")}</p>
          <ul>
            <li>{t("update.blockedPlay")}</li>
            <li>{t("update.blockedSamsung")}</li>
          </ul>
          <p>{t("update.blockedSafe")}</p>
        </div>
      </details>
    {/if}
    {#if updates.error}<p class="error" role="alert">{updates.error}</p>{/if}
    {#if offer.notes.trim()}
      <details>
        <summary>{t("update.notes")}</summary>
        <div class="notes">{plainNotes(offer.notes)}</div>
      </details>
    {/if}
  </section>
{/if}

{#if updates.reading && newer}
  {const page = $derived(() => { updates.reading = false; openPage(versionUrl({ version: newer.version, commit: "" })); })}
  {#snippet choices()}
    <button class="btn text" onclick={() => dismissUpdate(newer.version, true)}>{t("update.skip")}</button>
    <button class="btn primary" onclick={page}>{t("update.openPage")}</button>
  {/snippet}
  <Dialog label={t("update.available", { version: newer.version })} title={t("update.available", { version: newer.version })} width={560} onClose={() => (updates.reading = false)} onSubmit={page} footer={choices}>
    <div class="notes">{plainNotes(newer.notes) || t("update.noNotes")}</div>
    {#if updates.error}<p class="error" role="alert">{updates.error}</p>{/if}
    <p class="how">{t("update.how")}</p>
  </Dialog>
{/if}

{#if updates.asking}
  {#snippet footer()}
    <button class="btn text" onclick={cancelPermission}>{t("common.cancel")}</button>
    <button class="btn primary" onclick={openInstallSettings}>{t("update.openSettings")}</button>
  {/snippet}
  <Dialog label={t("update.permissionTitle")} title={t("update.permissionTitle")} width={520} onClose={cancelPermission} onSubmit={openInstallSettings} {footer}>
    <div class="permission">
      <p>{t("update.permissionBody")}</p>
      <ol>
        <li>{t("update.permissionStep1")}</li>
        <li>{t("update.permissionStep2")}</li>
        <li>{t("update.permissionStep3")}</li>
      </ol>
    </div>
  </Dialog>
{/if}

<style>
  .update {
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
  .picks {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  strong {
    flex: 1 1 auto;
    font-weight: 600;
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
  .how {
    margin: 12px 0 0;
    font-size: 13px;
    color: var(--text-soft);
  }
  .help {
    max-height: 40vh;
    overflow-y: auto;
  }
  .help :is(p, ul) {
    margin: 6px 0 0;
  }
  .help ul {
    padding-left: 20px;
  }
  .permission :is(p, li) {
    margin: 0 0 6px;
    color: var(--text-soft);
  }
</style>
