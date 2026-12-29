<script lang="ts">
  // Other AI programs (MCP): allowed or not, and how to add Kaboome to one.
  import { api, type McpInfo } from "./api";
  import { t } from "./i18n/index.svelte";
  import SettingRow from "./SettingRow.svelte";

  let { version, onAsk, onDeny }: { /** Changes when the answer did. */ version: number; onAsk: () => void; onDeny: () => void } = $props();

  let info = $state<McpInfo | null>(null);
  let proposals = $state(false);
  let copied = $state("");
  let error = $state("");

  $effect(() => {
    void version;
    copied = "";
    // Two quick clicks may be answered in the wrong order.
    let current = true;
    api
      .mcpInfo(proposals)
      .then((i) => current && ((info = i), (error = "")))
      .catch((e) => current && (error = String(e)));
    return () => (current = false);
  });

  async function copy(text: string) {
    try {
      await navigator.clipboard.writeText(text);
      copied = text;
    } catch {
      /* the text can be selected as well */
    }
  }
</script>

<SettingRow title={t("mcp.title")} hint={t(info?.allowed ? "mcp.on" : "mcp.off")}>
  {#if info?.allowed}
    <button class="btn text" onclick={onDeny}>{t("mcp.deny")}</button>
  {:else}
    <button class="btn text" onclick={onAsk} disabled={!info}>{t("mcp.allow")}</button>
  {/if}
</SettingRow>
{#if error}<p class="muted" role="alert">{error}</p>{/if}
{#if info?.allowed}
  <div class="how">
    {#if info.temporary}
      <p role="alert">{t("mcp.move")}</p>
    {:else}
      <label><input type="checkbox" class="switch" bind:checked={proposals} /><span>{t("mcp.proposals")}<small>{t("mcp.proposalsHint")}</small></span></label>
      {#each [[t("mcp.claudeCode"), info.claude], [t("mcp.config"), info.config]] as [title, text] (title)}
        <div class="line"><span>{title}</span><button class="btn text" onclick={() => copy(text)} aria-label={`${t("common.copy")}: ${title}`}>{t(copied === text ? "setup.copied" : "common.copy")}</button></div>
        <pre>{text}</pre>
      {/each}
      <p class="muted">{t("mcp.changed")}</p>
    {/if}
  </div>
{/if}

<style>
  .how {
    padding: 12px 0;
    border-bottom: 1px solid var(--line);
    font-size: 14px;
  }
  label {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  small {
    display: block;
    font-size: 13px;
    color: var(--text-soft);
  }
  .line {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-top: 10px;
  }
  pre {
    margin: 4px 0 0;
    padding: 10px 12px;
    border-radius: 12px;
    background: var(--bg-hover);
    font-size: 13px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    user-select: text;
  }
  p {
    margin: 10px 0 0;
    line-height: 1.45;
  }
  .muted {
    font-size: 13px;
    color: var(--text-soft);
  }
</style>
