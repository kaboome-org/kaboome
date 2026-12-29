<script lang="ts">
  // The phone's model on its way: offer, download, check. The system does the
  // download, so it goes on while the app is closed.
  import { onDestroy } from "svelte";
  import { api, type DeviceModelStatus } from "./api";
  import { t } from "./i18n/index.svelte";
  import { gigabytes } from "./size";

  let { model, onChange }: { model: DeviceModelStatus; onChange: () => void | Promise<void> } = $props();

  let metered = $state(false);
  let error = $state("");
  let working = $state(false);
  const busy = $derived(model.stage === "downloading" || model.stage === "waiting" || model.stage === "verifying");

  const timer = setInterval(() => busy && void onChange(), 1500);
  onDestroy(() => clearInterval(timer));

  async function run(what: () => Promise<void>) {
    error = "";
    working = true;
    try {
      await what();
      await onChange();
    } catch (e) {
      error = String(e);
    } finally {
      working = false;
    }
  }
</script>

<div class="setup">
  {#if busy}
    <strong role="status">{t(`phoneModel.${model.stage as "waiting"}`)}</strong>
    <progress max={model.bytes} value={model.done} aria-label={t(`phoneModel.${model.stage as "waiting"}`)}></progress>
    <p>{t("phoneModel.progress", { done: gigabytes(model.done), size: gigabytes(model.bytes) })} {t("phoneModel.background")}</p>
    {#if model.stage !== "verifying"}<button class="btn" onclick={() => run(api.deviceModelRemove)} disabled={working}>{t("phoneModel.cancel")}</button>{/if}
  {:else}
    <strong>{t("phoneModel.title")}</strong>
    <p>{t("phoneModel.body", { size: gigabytes(model.bytes) })}</p>
    {#if model.stage === "failed"}<p class="error" role="alert">{t("phoneModel.failed")}</p>{/if}
    <label><input type="checkbox" bind:checked={metered} /> {t("phoneModel.metered")}</label>
    <button class="btn primary" onclick={() => run(() => api.deviceModelDownload(metered))} disabled={working}>{t("phoneModel.download")}</button>
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</div>

<style>
  .setup {
    background: var(--warn-soft);
    border-radius: 20px;
    padding: 16px 18px;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 10px;
  }
  p {
    margin: 0;
    line-height: 1.45;
  }
  progress {
    width: 100%;
    accent-color: var(--accent);
  }
  label {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: 44px;
  }
  .error {
    color: var(--danger);
  }
</style>
