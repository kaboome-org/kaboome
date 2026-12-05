<script lang="ts">
  import { t, tn } from "./i18n/index.svelte";
  import { en, type Key } from "./i18n/en";
  import { onMount, tick } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { api, type AgentMessage, type AgentStep } from "./api";

  let {
    onProposals,
    onClose,
    plan = false,
  }: {
    onProposals: (n: number) => void;
    onClose: () => void;
    /** Opened with "Plan my day": the planning routine starts right away. */
    plan?: boolean;
  } = $props();

  /** What the model sees (user, assistant, tool messages). */
  let history = $state<AgentMessage[]>([]);
  /** What is shown: user/assistant bubbles and the tool steps in between. */
  let feed = $state<({ kind: "user" | "assistant"; text: string; proposals?: number } | { kind: "step"; step: AgentStep })[]>([]);
  let input = $state("");
  let busy = $state(false);
  let error = $state("");
  let models = $state<string[]>([]);
  let model = $state("");
  let scroller: HTMLDivElement;
  let field: HTMLTextAreaElement;

  /** Label of an assistant tool step; unknown tools show their name. */
  function toolLabel(tool: string): string {
    const key = `chat.tool.${tool}` as Key;
    return key in en ? t(key) : tool;
  }

  const examples: Key[] = ["chat.ex1", "chat.ex2", "chat.ex3"];

  onMount(() => {
    field.focus();
    api
      .agentModels()
      .then((r) => {
        models = r.models;
        model = r.current;
      })
      .catch((e) => (error = String(e)));
    if (plan) void send(t("chat.planPrompt"));
    const un = listen<AgentStep>("agent-step", (e) => {
      feed = [...feed, { kind: "step", step: e.payload }];
      scrollDown();
    });
    return () => {
      un.then((f) => f());
    };
  });

  async function scrollDown() {
    await tick();
    scroller.scrollTop = scroller.scrollHeight;
  }

  async function send(text = input) {
    text = text.trim();
    if (!text || busy) return;
    input = "";
    error = "";
    busy = true;
    feed = [...feed, { kind: "user", text }];
    scrollDown();
    try {
      const turn = await api.agentChat(history, text);
      history = [...history, ...turn.messages];
      const answer = turn.messages.at(-1)?.content ?? "";
      feed = [...feed, { kind: "assistant", text: answer, proposals: turn.proposals }];
      if (turn.proposals > 0) onProposals(turn.proposals);
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
      scrollDown();
      field.focus();
    }
  }

  async function changeModel() {
    await api.agentSetModel(model);
  }

  function reset() {
    history = [];
    feed = [];
    error = "";
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      send();
    }
  }

  /** Escapes everything, then allows **bold**, lists and line breaks. Model output
   *  may contain text from other people's events, so no HTML ever passes through. */
  function md(text: string): string {
    const esc = text.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);
    const lines = esc.split("\n");
    let html = "";
    let inList = false;
    for (const raw of lines) {
      const bullet = raw.match(/^\s*[*-]\s+(.*)$/);
      const line = (bullet ? bullet[1] : raw).replace(/\*\*(.+?)\*\*/g, "<strong>$1</strong>");
      if (bullet && !inList) {
        html += "<ul>";
        inList = true;
      }
      if (!bullet && inList) {
        html += "</ul>";
        inList = false;
      }
      html += bullet ? `<li>${line}</li>` : line ? `<p>${line}</p>` : "";
    }
    return inList ? html + "</ul>" : html;
  }
</script>

<aside class="chat" aria-labelledby="chat-title">
  <header>
    <strong id="chat-title">{t("chat.title")}</strong>
    <select bind:value={model} onchange={changeModel} title={t("chat.model")} aria-label={t("chat.model")}>
      {#each models as m (m)}<option value={m}>{m}</option>{/each}
      {#if !models.includes(model) && model}<option value={model}>{model}</option>{/if}
    </select>
    <button class="icon-btn" onclick={reset} title={t("chat.new")} aria-label={t("chat.new")}>↺</button>
    <button class="icon-btn" onclick={onClose} title={t("common.close")} aria-label={t("chat.close")}>✕</button>
  </header>

  <div class="feed" bind:this={scroller} role="log" aria-live="polite" aria-label={t("chat.log")}>
    {#if feed.length === 0}
      <div class="intro">
        <p>{t("chat.intro1")}</p>
        <p>{t("chat.intro2")}</p>
        <button class="example" onclick={() => send(t("chat.planPrompt"))}>✦ {t("chat.plan")}</button>
        {#each examples as ex (ex)}
          <button class="example" onclick={() => send(t(ex))}>{t(ex)}</button>
        {/each}
      </div>
    {/if}
    {#each feed as f, i (i)}
      {#if f.kind === "step"}
        <div class="step" class:fail={!f.step.ok} title={f.step.summary}>
          {f.step.ok ? "✓" : "✗"} {toolLabel(f.step.tool)}
        </div>
      {:else}
        <div class="bubble {f.kind}">
          {#if f.kind === "assistant"}{@html md(f.text)}{:else}{f.text}{/if}
          {#if f.kind === "assistant" && f.proposals}
            <div class="proposals">{tn("chat.proposals", f.proposals)}</div>
          {/if}
        </div>
      {/if}
    {/each}
    {#if busy}<div class="thinking" role="status" aria-label={t("chat.thinking")}><span></span><span></span><span></span></div>{/if}
    {#if error}<div class="error" role="alert">{error}</div>{/if}
  </div>

  <div class="compose">
    <textarea
      rows="2"
      placeholder={t("chat.placeholder")}
      aria-label={t("chat.message")}
      bind:value={input}
      bind:this={field}
      onkeydown={onKey}
      disabled={busy}
    ></textarea>
    <button class="btn primary" onclick={() => send()} disabled={busy || !input.trim()}>{t("chat.send")}</button>
  </div>
</aside>

<style>
  .chat {
    width: 380px;
    flex: none;
    border-left: 1px solid var(--line);
    display: flex;
    flex-direction: column;
    background: var(--bg-soft);
    min-height: 0;
  }
  header {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 8px 8px 8px 16px;
    border-bottom: 1px solid var(--line);
  }
  header strong {
    flex: 1;
    font-weight: 500;
  }
  header select {
    max-width: 170px;
    font-size: 12px;
    padding: 4px 6px;
  }
  .feed {
    flex: 1;
    overflow-y: auto;
    padding: 16px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .intro {
    color: var(--text-soft);
    font-size: 13px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .intro p {
    margin: 0;
  }
  .example {
    text-align: left;
    border: 1px solid var(--line);
    background: var(--surface);
    border-radius: 12px;
    padding: 8px 12px;
    color: var(--text);
  }
  .example:hover {
    background: var(--bg-hover);
  }
  .bubble {
    max-width: 92%;
    padding: 8px 12px;
    border-radius: 14px;
    user-select: text;
    font-size: 13.5px;
    white-space: pre-wrap;
  }
  .bubble.user {
    align-self: flex-end;
    background: var(--accent);
    color: var(--bg);
    border-bottom-right-radius: 4px;
  }
  .bubble.assistant {
    align-self: flex-start;
    background: var(--surface);
    border: 1px solid var(--line);
    border-bottom-left-radius: 4px;
    white-space: normal;
  }
  .bubble :global(p) {
    margin: 0 0 6px;
  }
  .bubble :global(p:last-child) {
    margin-bottom: 0;
  }
  .bubble :global(ul) {
    margin: 4px 0;
    padding-left: 18px;
  }
  .proposals {
    margin-top: 8px;
    font-size: 12px;
    font-weight: 600;
    color: var(--warn);
  }
  .step {
    align-self: flex-start;
    font-size: 11.5px;
    color: var(--text-soft);
    background: var(--bg-hover);
    border-radius: 999px;
    padding: 2px 10px;
  }
  .step.fail {
    color: var(--danger);
    background: var(--danger-soft);
  }
  .thinking {
    display: flex;
    gap: 4px;
    padding: 8px 4px;
  }
  .thinking span {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--text-soft);
    animation: blink 1.2s infinite;
  }
  .thinking span:nth-child(2) {
    animation-delay: 0.2s;
  }
  .thinking span:nth-child(3) {
    animation-delay: 0.4s;
  }
  @keyframes blink {
    0%,
    80%,
    100% {
      opacity: 0.25;
    }
    40% {
      opacity: 1;
    }
  }
  .error {
    background: var(--danger-soft);
    color: var(--danger);
    border-radius: var(--radius);
    padding: 8px 12px;
    font-size: 13px;
  }
  .compose {
    display: flex;
    gap: 8px;
    padding: 12px;
    border-top: 1px solid var(--line);
    align-items: flex-end;
  }
  .compose textarea {
    flex: 1;
    resize: none;
  }
</style>
