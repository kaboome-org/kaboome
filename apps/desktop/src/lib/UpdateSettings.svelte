<!-- Updates in the side menu: the daily check on or off, and "Check now". Only where the app updates itself. -->
<script lang="ts">
  import { api } from "./api";
  import { t } from "./i18n/index.svelte";
  import { updates } from "./updates.svelte";

  let { onResult }: { onResult: (text: string, kind: "ok" | "error") => void } = $props();
  let checking = $state(false);

  async function enable(on: boolean) {
    try {
      updates.status = await api.updateEnable(on);
    } catch (e) {
      onResult(String(e), "error");
    }
  }

  async function check() {
    checking = true;
    try {
      const status = await api.updateCheck();
      updates.status = status;
      // A new version shows up in the banner.
      onResult(t(status.offer ? "update.available" : "update.upToDate", { version: status.offer?.version ?? status.current }), "ok");
    } catch (e) {
      onResult(String(e), "error");
    } finally {
      checking = false;
    }
  }
</script>

{#if updates.status?.supported}
  <section aria-labelledby="update-title">
    <h3 id="update-title">{t("update.title")} <span class="version">{updates.status.current}</span></h3>
    <label>
      <input type="checkbox" checked={updates.status.enabled} onchange={(e) => enable(e.currentTarget.checked)} />
      {t("update.auto")}
    </label>
    <p>{t("update.autoHint")}</p>
    <button class="btn small" onclick={check} disabled={checking} aria-busy={checking}>{checking ? t("update.checking") : t("update.checkNow")}</button>
  </section>
{/if}

<style>
  h3 {
    margin: 0 0 6px;
    font-size: 13px;
    font-weight: 600;
  }
  .btn.small {
    padding: 4px 12px;
    font-size: 12px;
  }
  label {
    display: flex;
    gap: 6px;
    align-items: center;
    font-size: 13px;
  }
  p {
    margin: 4px 0;
    font-size: 12px;
    color: var(--text-soft);
  }
  .version {
    font-weight: 400;
    color: var(--text-soft);
  }
</style>
