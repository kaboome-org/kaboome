<script lang="ts">
  // What can be added: an account with a calendar, a group, a calendar to read along.
  import type { Provider } from "./api";
  import Dialog from "./Dialog.svelte";
  import { t } from "./i18n/index.svelte";
  import Icon, { type IconName } from "./Icon.svelte";

  let {
    canContext,
    onAdd,
    onJoin,
    onContext,
    onClose,
  }: {
    /** A calendar to read along needs a signed-in account. */
    canContext: boolean;
    /** Adds the calendar and signs in to it. */
    onAdd: (name: string, provider: Provider) => Promise<void>;
    onJoin: () => void;
    onContext: () => void;
    onClose: () => void;
  } = $props();

  let provider = $state<Provider | null>(null);
  let name = $state("");
  let busy = $state(false);
  async function add() {
    if (!provider || !name.trim() || busy) return;
    busy = true;
    await onAdd(name.trim(), provider);
    busy = false;
  }
  const choices: { key: "google" | "outlook" | "group" | "context"; icon: IconName; go: () => void }[] = [
    { key: "google", icon: "calendar", go: () => (provider = "google") },
    { key: "outlook", icon: "calendar", go: () => (provider = "outlook") },
    { key: "group", icon: "people", go: () => onJoin() },
    { key: "context", icon: "focus", go: () => onContext() },
  ];
</script>

{#snippet footer()}
  <button class="btn text" onclick={() => (provider = null)}>{t("common.back")}</button>
  <button class="btn primary" onclick={add} disabled={busy || !name.trim()}>{t("side.signIn")}</button>
{/snippet}

<Dialog label={t("side.addCalendar")} title={t("side.addCalendar")} width={500} {onClose} onBack={provider ? () => (provider = null) : undefined} onSubmit={add} footer={provider ? footer : undefined}>
  {#if provider}
    <p>{t(provider === "google" ? "add.nameGoogle" : "add.nameOutlook")}</p>
    <form onsubmit={(e) => { e.preventDefault(); void add(); }}>
      <!-- svelte-ignore a11y_autofocus -->
      <input type="text" bind:value={name} placeholder={t("side.newCalendarName")} aria-label={t("side.newCalendarName")} maxlength="80" autofocus />
    </form>
  {:else}
    <ul>
      {#each choices as c (c.key)}
        <li>
          <button class={c.key} onclick={c.go} disabled={c.key === "context" && !canContext}>
            <span class="ic"><Icon name={c.icon} /></span>
            <span><strong>{t(`add.${c.key}`)}</strong><small>{t(c.key === "context" && !canContext ? "add.contextNeeds" : `add.${c.key}Hint`)}</small></span>
          </button>
        </li>
      {/each}
    </ul>
  {/if}
</Dialog>

<style>
  p {
    margin: 0;
    color: var(--text-soft);
    line-height: 1.5;
  }
  input {
    width: 100%;
    min-height: 48px;
    font-size: 16px;
  }
  ul {
    list-style: none;
    margin: 0 -10px;
    padding: 0;
  }
  li button {
    width: 100%;
    min-height: 68px;
    display: flex;
    align-items: center;
    gap: 14px;
    border: 0;
    border-radius: var(--radius);
    background: none;
    padding: 10px;
    text-align: left;
  }
  li button:hover:not(:disabled) {
    background: var(--bg-hover);
  }
  li button:disabled {
    opacity: 0.6;
    cursor: default;
  }
  .ic {
    --c: var(--cal-0);
    width: 40px;
    height: 40px;
    flex: none;
    border-radius: 14px;
    display: grid;
    place-items: center;
    background: color-mix(in srgb, var(--c) var(--tint), var(--surface));
    color: color-mix(in srgb, var(--c) var(--ink), var(--text));
  }
  .group .ic {
    --c: var(--cal-1);
  }
  .context .ic {
    background: var(--state-bg);
    color: var(--state-text);
  }
  strong {
    display: block;
    font-weight: 600;
    font-size: 15px;
  }
  small {
    display: block;
    font-size: 13px;
    line-height: 1.4;
    color: var(--text-soft);
  }
</style>
