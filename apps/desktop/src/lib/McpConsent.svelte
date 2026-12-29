<script lang="ts">
  // Before other AI programs may read the calendar: who then sees what.
  import Dialog from "./Dialog.svelte";
  import { t } from "./i18n/index.svelte";

  let { onYes, onClose }: { onYes: () => void; onClose: () => void } = $props();
</script>

<Dialog label={t("mcp.askTitle")} title={t("mcp.askTitle")} role="alertdialog" above {onClose}>
  <p>{t("mcp.askLead")}</p>
  <ul>
    <li>{t("mcp.askEvents")}</li>
    <li>{t("mcp.askTasks")}</li>
    <li>{t("mcp.askContext")}</li>
  </ul>
  <p>{t("mcp.askLimits")}</p>
  <p>{t("mcp.askNever")}</p>
  {#snippet footer()}
    <button class="btn text" onclick={onClose}>{t("common.cancel")}</button>
    <button class="btn primary" onclick={onYes}>{t("mcp.askYes")}</button>
  {/snippet}
</Dialog>

<style>
  p,
  li {
    line-height: 1.5;
  }
  p {
    margin: 8px 0;
  }
  ul {
    margin: 8px 0;
    padding-left: 20px;
  }
</style>
