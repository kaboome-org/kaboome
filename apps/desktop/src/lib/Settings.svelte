<script lang="ts" module>
  export type SettingsTab = "general" | "calendars" | "assistant" | "planning" | "devices";
</script>

<script lang="ts">
  // The frame of the settings: tabs beside the content, above it on phones. What
  // is in them comes from the app, which has the commands for it.
  import type { Snippet } from "svelte";
  import Dialog from "./Dialog.svelte";
  import { t } from "./i18n/index.svelte";

  let {
    tab,
    tabs,
    content,
    onTab,
    onClose,
  }: { tab: SettingsTab; tabs: SettingsTab[]; content: Snippet<[SettingsTab]>; onTab: (tab: SettingsTab) => void; onClose: () => void } = $props();
</script>

<Dialog label={t("settings.title")} title={t("settings.title")} width={860} full {onClose}>
  <div class="settings">
    <nav aria-label={t("settings.title")}>
      {#each tabs as x (x)}
        <button class={{ on: x === tab }} aria-current={x === tab ? "page" : undefined} onclick={() => onTab(x)}>{t(`settings.${x}`)}</button>
      {/each}
    </nav>
    <div class="content">
      <h3>{t(`settings.${tab}`)}</h3>
      {@render content(tab)}
    </div>
  </div>
</Dialog>

<style>
  .settings {
    display: flex;
    gap: 28px;
    min-height: min(480px, 60vh);
  }
  nav {
    flex: none;
    width: 200px;
    margin-left: -14px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    position: sticky;
    top: 0;
    align-self: flex-start;
  }
  nav button {
    min-height: 48px;
    border: 0;
    border-radius: var(--radius);
    background: none;
    padding: 8px 14px;
    text-align: left;
    font-weight: 500;
  }
  nav button:hover {
    background: var(--bg-hover);
  }
  nav .on,
  nav .on:hover {
    background: var(--accent-soft);
    color: var(--on-accent-soft);
    font-weight: 600;
  }
  .content {
    flex: 1;
    min-width: 0;
  }
  h3 {
    margin: 8px 0 4px;
    font-size: 18px;
    font-weight: 600;
  }
  @media (max-width: 760px) {
    .settings {
      flex-direction: column;
      gap: 12px;
      min-height: 0;
    }
    nav {
      width: auto;
      margin: 0;
      flex-direction: row;
      flex-wrap: wrap;
      gap: 8px;
      position: static;
      align-self: auto;
    }
    nav button {
      min-height: 44px;
      border: 1px solid var(--line);
      border-radius: 12px;
      padding: 0 14px;
    }
    nav .on {
      border-color: transparent;
    }
    h3 {
      display: none;
    }
  }
</style>
