<script lang="ts">
  // What is missing before Claude can answer: the program, or the sign-in. The
  // pasted code goes to Claude Code and is forgotten here right away.
  import { onDestroy } from "svelte";
  import { api, type ClaudeStatus } from "./api";
  import { t } from "./i18n/index.svelte";

  let { status, onReady }: { status: ClaudeStatus; onReady: () => void | Promise<void> } = $props();

  let path = $state("");
  let url = $state("");
  let code = $state("");
  let error = $state("");
  let working = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  let gone = false;

  onDestroy(() => {
    gone = true;
    clearTimeout(timer);
    if (url) void api.claudeLoginCancel();
  });

  async function attempt(what: () => Promise<void>) {
    error = "";
    working = true;
    try {
      await what();
    } catch (e) {
      error = String(e);
    } finally {
      working = false;
    }
  }

  const signIn = () =>
    attempt(async () => {
      url = await api.claudeLogin();
      if (gone) await api.claudeLoginCancel();
      else timer = setTimeout(poll, 1000);
    });

  /** The browser may finish the sign-in by itself, without a code. */
  async function poll() {
    try {
      if (await api.claudeLoginDone()) {
        url = "";
        await onReady();
      } else if (!gone) timer = setTimeout(poll, 1000);
    } catch (e) {
      url = "";
      error = String(e);
    }
  }

  const sendCode = () =>
    attempt(async () => {
      const c = code;
      code = "";
      await api.claudeLoginCode(c);
    });

  const usePath = () =>
    attempt(async () => {
      await api.claudeSetPath(path);
      await onReady();
    });
</script>

<div class="setup" role="status">
  {#if status === "missing"}
    <strong>{t("claude.missingTitle")}</strong>
    <p>{t("claude.missingBody")}</p>
    <button class="btn primary" onclick={() => api.openUrl("https://code.claude.com/docs/en/setup")}>{t("claude.install")}</button>
    <input bind:value={path} placeholder={t("claude.path")} aria-label={t("claude.path")} spellcheck="false" />
    <div class="actions">
      {#if path.trim()}<button class="btn" onclick={usePath} disabled={working}>{t("claude.usePath")}</button>{/if}
      <button class="btn" onclick={() => onReady()} disabled={working}>{t("chat.ollama.retry")}</button>
    </div>
  {:else if url}
    <strong>{t("claude.signInTitle")}</strong>
    <p>{t("claude.waiting")}</p>
    <form onsubmit={(e) => { e.preventDefault(); void sendCode(); }}>
      <input bind:value={code} placeholder={t("claude.code")} aria-label={t("claude.code")} autocomplete="off" spellcheck="false" />
      <button class="btn primary" disabled={working || !code.trim()}>{t("claude.confirm")}</button>
    </form>
    <button class="btn text" onclick={() => api.openUrl(url)}>{t("claude.openAgain")}</button>
  {:else}
    <strong>{t("claude.signInTitle")}</strong>
    <p>{t("claude.signInBody")}</p>
    <button class="btn primary" onclick={signIn} disabled={working}>{working ? t("claude.checking") : t("claude.signIn")}</button>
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
  input {
    width: 100%;
  }
  form {
    width: 100%;
    display: flex;
    gap: 8px;
  }
  form input {
    flex: 1;
    min-width: 0;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .error {
    color: var(--danger);
  }
</style>
