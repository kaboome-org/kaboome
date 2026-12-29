<script lang="ts">
  // Before Claude answers for the first time: what then goes to whom.
  import Dialog from "./Dialog.svelte";
  import { t } from "./i18n/index.svelte";

  let { onYes, onClose }: { onYes: () => void; onClose: () => void } = $props();
</script>

<Dialog label={t("claude.askTitle")} title={t("claude.askTitle")} role="alertdialog" above {onClose}>
  <p>{t("claude.askLead")}</p>
  <ul>
    <li>{t("claude.askChat")}</li>
    <li>{t("claude.askContext")}</li>
    <li>{t("claude.askLookup")}</li>
  </ul>
  <p>{t("claude.askSame")}</p>
  {#snippet footer()}
    <button class="btn text" onclick={onClose}>{t("common.cancel")}</button>
    <button class="btn primary" onclick={onYes}>{t("claude.askYes")}</button>
  {/snippet}
</Dialog>

<style>
  p,
  li {
    line-height: 1.5;
  }
  ul {
    margin: 8px 0;
    padding-left: 20px;
  }
</style>
