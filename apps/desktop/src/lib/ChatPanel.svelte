<script lang="ts">
  import { t, tn } from "./i18n/index.svelte";
  import { en, type Key } from "./i18n/en";
  import { onMount, tick, untrack } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { api, type AgentMessage, type AgentStep, type ChatSummary, type OllamaState } from "./api";
  import { fmtDayMonth, fmtTime } from "./dates";

  let {
    onProposals,
    onClose,
    plan = 0,
    shown = true,
    fill = false,
  }: {
    onProposals: (n: number) => void;
    onClose: () => void;
    /** Counts up with every "Plan my day": the planning routine starts right away. */
    plan?: number;
    /** The panel stays loaded behind the task list, so a chat goes on. */
    shown?: boolean;
    /** Takes the free width (the calendar is hidden) instead of a fixed column. */
    fill?: boolean;
  } = $props();

  /** The saved chat this conversation continues (data/chats/<id>.json). */
  let chatId = $state<string | null>(null);
  let showHistory = $state(false);
  let query = $state("");
  let past = $state<ChatSummary[]>([]);

  async function loadPast() {
    try {
      past = await api.chats(query);
    } catch (e) {
      error = String(e);
    }
  }

  function toggleHistory() {
    showHistory = !showHistory;
    if (showHistory) void loadPast();
  }

  /** What is shown for a saved conversation: bubbles and the tool steps between them. */
  function feedOf(messages: AgentMessage[]): typeof feed {
    const out: typeof feed = [];
    for (const m of messages) {
      if (m.role === "user") out.push({ kind: "user", text: m.content });
      else if (m.role === "assistant" && m.content.trim()) out.push({ kind: "assistant", text: m.content });
      else if (m.role === "tool")
        out.push({
          kind: "step",
          step: { tool: m.tool_name ?? "", args: {}, ok: !m.content.startsWith("Error:"), summary: m.content.split("\n").slice(0, 3).join(" · ") },
        });
    }
    return out;
  }

  async function openPast(id: string) {
    try {
      const chat = await api.openChat(id);
      history = chat.messages;
      feed = feedOf(chat.messages);
      chatId = chat.id;
      showHistory = false;
      error = "";
      scrollDown();
    } catch (e) {
      error = String(e);
    }
  }

  async function deletePast(c: ChatSummary) {
    try {
      await api.deleteChat(c.id);
      if (chatId === c.id) reset();
      await loadPast();
    } catch (e) {
      error = String(e);
    }
  }

  function when(iso: string): string {
    const d = new Date(iso);
    return `${fmtDayMonth(d)} ${fmtTime(d)}`;
  }

  /** What the model sees (user, assistant, tool messages). */
  let history = $state<AgentMessage[]>([]);
  /** What is shown: user/assistant bubbles and the tool steps in between. */
  let feed = $state<({ kind: "user" | "assistant"; text: string; proposals?: number } | { kind: "step"; step: AgentStep })[]>([]);
  let input = $state("");
  let busy = $state(false);
  let error = $state("");
  let models = $state<string[]>([]);
  let model = $state("");
  /** Unknown until the first check; then the help card shows what is missing. */
  let ollama = $state<OllamaState | null>(null);
  let checking = $state(false);
  let starting = $state(false);
  let startFailed = $state(false);
  const help = $derived(ollama === null ? null : ollama !== "running" ? ollama : models.length === 0 ? "noModels" : null);

  /** Asks whether Ollama answers and which models it has. */
  async function check() {
    checking = true;
    try {
      const r = await api.agentModels();
      models = r.models;
      model = r.current;
      ollama = r.ollama;
      if (help) error = ""; // the card says it better than the raw error
    } catch (e) {
      error = String(e);
    } finally {
      checking = false;
    }
  }

  async function startOllama() {
    starting = true;
    startFailed = false;
    try {
      startFailed = (await api.agentStartOllama()) !== "running";
    } catch (e) {
      error = String(e);
    } finally {
      starting = false;
    }
    await check();
  }
  let scroller: HTMLDivElement;
  let field: HTMLTextAreaElement;

  /** Label of an assistant tool step; unknown tools show their name. */
  function toolLabel(tool: string): string {
    const key = `chat.tool.${tool}` as Key;
    return key in en ? t(key) : tool;
  }

  const examples: Key[] = ["chat.ex1", "chat.ex2", "chat.ex3"];

  onMount(() => {
    void check();
    const un = listen<AgentStep>("agent-step", (e) => {
      feed = [...feed, { kind: "step", step: e.payload }];
      scrollDown();
    });
    return () => {
      un.then((f) => f());
    };
  });

  let planned = 0;
  $effect(() => {
    if (plan <= planned) return;
    planned = plan;
    untrack(() => void send(t("chat.planPrompt")));
  });
  $effect(() => {
    if (shown) field.focus();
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
      const turn = await api.agentChat(history, text, chatId);
      history = [...history, ...turn.messages];
      chatId = turn.chat_id;
      const answer = turn.messages.at(-1)?.content ?? "";
      feed = [...feed, { kind: "assistant", text: answer, proposals: turn.proposals }];
      if (turn.proposals > 0) onProposals(turn.proposals);
    } catch (e) {
      error = String(e);
      void check();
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
    chatId = null;
    showHistory = false;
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

<aside class="chat" hidden={!shown} class:fill aria-labelledby="chat-title">
  <header>
    <strong id="chat-title">{t("chat.title")}</strong>
    <select bind:value={model} onchange={changeModel} title={t("chat.model")} aria-label={t("chat.model")}>
      {#each models as m (m)}<option value={m}>{m}</option>{/each}
      {#if !models.includes(model) && model}<option value={model}>{model}</option>{/if}
    </select>
    <button class="icon-btn" class:on={showHistory} onclick={toggleHistory} aria-pressed={showHistory} title={t("chat.history")} aria-label={t("chat.history")}>🕘</button>
    <button class="icon-btn" onclick={reset} title={t("chat.new")} aria-label={t("chat.new")}>↺</button>
    <button class="icon-btn" onclick={onClose} title={t("common.close")} aria-label={t("chat.close")}>✕</button>
  </header>

  {#if showHistory}
    <div class="past">
      <input
        type="search"
        placeholder={t("chat.searchPlaceholder")}
        aria-label={t("chat.search")}
        bind:value={query}
        oninput={loadPast}
      />
      <ul>
        {#each past as c (c.id)}
          <li class:current={c.id === chatId}>
            <button class="open" onclick={() => openPast(c.id)}>
              <span class="tt">{c.title || t("common.untitledPlain")}</span>
              <span class="meta">{when(c.updated)} · {c.snippet}</span>
            </button>
            <button class="icon-btn" onclick={() => deletePast(c)} title={t("chat.deleteChat")} aria-label={t("chat.deleteChatLabel", { title: c.title })}>✕</button>
          </li>
        {:else}
          <li class="muted">{query ? t("chat.noneFound") : t("chat.noneYet")}</li>
        {/each}
      </ul>
    </div>
  {/if}

  <div class="feed" class:gone={showHistory} bind:this={scroller} role="log" aria-live="polite" aria-label={t("chat.log")}>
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
    {#if help}
      <div class="setup" role="status">
        {#if help === "missing"}
          <strong>{t("chat.ollama.missingTitle")}</strong>
          <p>{t("chat.ollama.missingBody")}</p>
          <button class="btn primary" onclick={() => api.openUrl("https://ollama.com/download")}>{t("chat.ollama.download")}</button>
          <p>{t("chat.ollama.afterInstall")}</p>
        {:else if help === "stopped"}
          <strong>{t("chat.ollama.stoppedTitle")}</strong>
          <p>{t("chat.ollama.stoppedBody")}</p>
          <button class="btn primary" onclick={startOllama} disabled={starting}>
            {starting ? t("chat.ollama.starting") : t("chat.ollama.start")}
          </button>
          {#if startFailed}<p>{t("chat.ollama.startFailed")}</p>{/if}
        {:else}
          <strong>{t("chat.ollama.noModelsTitle")}</strong>
          <p>{t("chat.ollama.noModelsBody")}</p>
        {/if}
        <button class="btn" onclick={check} disabled={checking || starting}>
          {checking ? t("chat.ollama.checking") : t("chat.ollama.retry")}
        </button>
      </div>
    {/if}
    {#if error}<div class="error" role="alert">{error}</div>{/if}
  </div>

  <div class="compose">
    <textarea
      rows="3"
      placeholder={t("chat.placeholder")}
      aria-label={t("chat.message")}
      bind:value={input}
      bind:this={field}
      onkeydown={onKey}
      disabled={busy}
    ></textarea>
    <button
      class="send"
      onclick={() => send()}
      disabled={busy || !input.trim()}
      title={t("chat.send")}
      aria-label={t("chat.send")}
    >
      <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true">
        <path fill="currentColor" d="M3.4 20.4 21.85 12.5a.55.55 0 0 0 0-1L3.4 3.6a.5.5 0 0 0-.7.6L5 11l9 1-9 1-2.3 6.8a.5.5 0 0 0 .7.6Z" />
      </svg>
    </button>
  </div>
</aside>

<style>
  .chat {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .chat.fill .feed,
  .chat.fill .compose,
  .chat.fill .past {
    width: 100%;
    max-width: 820px;
    align-self: center;
  }
  .past {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 12px 16px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .past input {
    width: 100%;
  }
  .past ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .past li {
    display: flex;
    align-items: center;
    gap: 4px;
    border-radius: 10px;
  }
  .past li.current {
    background: var(--bg-hover);
  }
  .past .open {
    flex: 1;
    min-width: 0;
    text-align: left;
    border: 0;
    background: none;
    padding: 6px 8px;
    display: flex;
    flex-direction: column;
    color: var(--text);
  }
  .past .open:hover {
    background: var(--bg-hover);
    border-radius: 10px;
  }
  .past .tt {
    font-size: 13px;
    font-weight: 500;
  }
  .past .meta {
    font-size: 11.5px;
    color: var(--text-soft);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .feed.gone {
    display: none;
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
    color: var(--on-accent);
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
  .setup {
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    padding: 12px 14px;
    font-size: 13px;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 8px;
  }
  .setup p {
    margin: 0;
    color: var(--text-soft);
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
    min-width: 0;
    min-height: 64px;
    resize: none;
  }
  /* Round send button with only a paper plane, so the text field gets the room. */
  .send {
    flex: none;
    width: 36px;
    height: 36px;
    padding: 0;
    border: 0;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: var(--accent);
    color: var(--on-accent);
  }
  .send:hover:not(:disabled) {
    filter: brightness(1.08);
  }
  .send:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .send svg {
    margin-left: 2px;
  }
</style>
