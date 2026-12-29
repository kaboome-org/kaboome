<script lang="ts">
  import { onMount } from "svelte";
  import { api } from "../api";
  import Dialog from "../Dialog.svelte";
  import { t } from "../i18n/index.svelte";
  let { token, close }: { token: string; close: (ok: boolean) => void } = $props();
  let row = $state<Awaited<ReturnType<typeof api.mailArchivePreview>> | null>(null);
  let busy = $state(false);
  let error = $state("");
  onMount(() => {
    void api.mailArchivePreview(token).then(r => row = r).catch(e => error = String(e));
  });
  async function confirm() {
    if (!row || busy || error) return;
    busy = true;
    try {
      await api.mailArchiveConfirm(token);
      close(true);
    } catch (e) {
      error = String(e);
    } finally { busy = false; }
  }
</script>

<Dialog title={t("mail.archiveQuestion")} label={t("mail.archiveQuestion")} onClose={() => { if (!busy) close(false); }}>
  {#if error}<p role="alert">{error}</p>
  {:else if row}
    <p>{row.source} · {row.sender}</p>
    <p><strong>{row.title || t("common.untitled")}</strong></p>
  {:else}<p role="status">{t("mail.busy")}</p>{/if}
  <button class="btn text" disabled={busy} onclick={() => close(false)}>{t("common.cancel")}</button>
  <button class="btn primary" disabled={!row || busy || !!error} onclick={confirm}>{busy ? t("mail.busy") : t("mail.archiveButton")}</button>
</Dialog>
<style>p { overflow-wrap:anywhere }</style>
