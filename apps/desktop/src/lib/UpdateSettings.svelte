<!-- Updates in the settings: the daily check on or off, and "Check now". Only where the app updates itself. -->
<script lang="ts">
  import { api } from "./api";
  import { t } from "./i18n/index.svelte";
  import SettingRow from "./SettingRow.svelte";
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
  <SettingRow title={t("update.auto")} hint={t("update.autoHint")}>
    <input type="checkbox" class="switch" checked={updates.status.enabled} onchange={(e) => enable(e.currentTarget.checked)} aria-label={t("update.auto")} />
  </SettingRow>
  <SettingRow title={t("update.title")} hint={t("update.version", { version: updates.status.current })}>
    <button class="btn tonal" onclick={check} disabled={checking} aria-busy={checking}>{checking ? t("update.checking") : t("update.checkNow")}</button>
  </SettingRow>
{/if}
