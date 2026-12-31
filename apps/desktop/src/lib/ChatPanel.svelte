<script lang="ts">
  import { t, tn } from "./i18n/index.svelte";
  import { en, type Key } from "./i18n/en";
  import { onMount, tick, untrack } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { api, CLAUDE_SIGNED_OUT, type AgentBackend, type AgentMessage, type AgentStep, type ChatSummary, type ClaudeCli, type ClaudeStatus, type DeviceModelStatus, type OllamaState, type ReviewItem, type Proposal } from "./api";
  import { fmtDayMonth, fmtTime } from "./dates";
  import ClaudeSetup from "./ClaudeSetup.svelte";
  import DeviceSetup from "./DeviceSetup.svelte";
  import Icon from "./Icon.svelte";
  import Markdown from "./Markdown.svelte";
  import ProposalCard from "./ProposalCard.svelte";
  import { latest } from "./proposals";

  let {
    onProposals,
    pending,
    onApprove,
    onReject,
    onReview,
    plan = 0,
    shown = true,
    fill = false,
    backend,
    chosen = "",
    onChoose,
    onLink,
  }: {
    /** Something was proposed: loads the review anew. */
    onProposals: () => Promise<void>;
    /** Everything that waits in the review. */
    pending: ReviewItem[];
    onApprove: (items: ReviewItem[]) => Promise<boolean>;
    onReject: (items: ReviewItem[]) => Promise<boolean>;
    onReview: () => void;
    /** Counts up with every "Plan my day": the planning routine starts right away. */
    plan?: number;
    /** The panel stays loaded behind the task list, so a chat goes on. */
    shown?: boolean;
    /** Takes the free width (the calendar is hidden) instead of a fixed column. */
    fill?: boolean;
    /** Who answers on this device. */
    backend: AgentBackend;
    /** The model chosen last, known before the list has been asked for. */
    chosen?: string;
    /** Another model was picked. Whether it answers from now on shows in `backend` and `chosen`. */
    onChoose: (backend: AgentBackend, model: string) => void | Promise<void>;
    /** A link in an answer: asks, then opens it. */
    onLink: (url: string) => void;
  } = $props();

  /** The saved chat this conversation continues (data/chats/<id>.json). */
  let chatId = $state<string | null>(null);
  let showHistory = $state(false);
  let query = $state("");
  let past = $state<ChatSummary[]>([]);

  async function loadPast() {
    try {
      const asked = query;
      const found = await api.chats(asked);
      // Answers may overtake each other while someone types.
      if (asked === query) past = found;
    } catch (e) {
      error = String(e);
    }
  }

  function toggleHistory() {
    showHistory = !showHistory;
    if (showHistory) void loadPast();
  }

  /** What is shown for a saved conversation: bubbles and the tool steps between them. */
  function feedOf(messages: AgentMessage[], proposals: Record<string, Proposal[]> = {}): typeof feed {
    const out: typeof feed = [];
    for (const [i, m] of messages.entries()) {
      if (m.role === "user") out.push({ kind: "user", text: m.content });
      else if (m.role === "assistant" && m.content.trim()) out.push({ kind: "assistant", text: m.content, proposals: proposals[i] });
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
      // First what is still open, or the cards would call everything decided.
      if (Object.keys(chat.proposals ?? {}).length) await onProposals().catch((e) => (error = String(e)));
      shownChat++;
      history = chat.messages;
      feed = feedOf(chat.messages, chat.proposals);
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
  let feed = $state<({ kind: "user" | "assistant"; text: string; proposals?: Proposal[] } | { kind: "step"; step: AgentStep })[]>([]);
  /** Another conversation gets new cards: what was decided in one must not show in the next. */
  let shownChat = $state(0);
  /** The card under each answer: what it proposed and no later one changed again. */
  const cards = $derived(latest(feed.map((f) => (f.kind === "assistant" ? f.proposals : undefined))));
  let input = $state("");
  let busy = $state(false);
  let error = $state("");
  /** The local models that are there, and Claude's. */
  let models = $state<string[]>([]);
  let claudeModels = $state<string[]>([]);
  let localModel = $state("");
  let model = $state("");
  /** Always one local entry, so there is a way back when Ollama does not run. */
  const local = $derived.by(() => {
    const known = backend === "claude" ? localModel : model;
    return known && !models.includes(known) && (backend !== "claude" || models.length === 0) ? [...models, known] : models;
  });
  /** Ollama has models that run in its cloud: left out, and said so. */
  let cloudHidden = $state(false);
  /** Unknown until the first check; then the help card shows what is missing. */
  let ollama = $state<OllamaState | null>(null);
  let claude = $state<ClaudeStatus | null>(null);
  let claudeCli = $state<ClaudeCli | null>(null);
  let device = $state<DeviceModelStatus | null>(null);
  let checking = $state(false);
  let starting = $state(false);
  let startFailed = $state(false);
  const help = $derived(backend !== "ollama" || ollama === null ? null : ollama !== "running" ? ollama : models.length === 0 ? "noModels" : null);

  /** Asks whether Ollama answers and which models it has. */
  let checks = 0;
  async function check() {
    const mine = ++checks;
    // Asked before another check or another choice: its answer is out of date.
    const late = () => mine !== checks;
    checking = true;
    try {
      const r = await api.agentModels();
      if (late() || r.backend !== backend) return;
      models = r.models;
      localModel = r.local_model;
      claudeModels = r.claude_models;
      model = r.current;
      cloudHidden = r.cloud_hidden;
      ollama = r.ollama;
      claude = r.claude;
      claudeCli = r.claude_cli;
      device = r.backend === "device" ? await api.deviceModel() : null;
      if (help) error = ""; // the card says it better than the raw error
    } catch (e) {
      if (!late()) error = String(e);
    } finally {
      if (!late()) checking = false;
    }
  }

  // Another model does not get to see this conversation unasked: it starts a new one.
  let asked = untrack(() => backend);
  $effect(() => {
    if (backend === asked) return;
    asked = backend;
    untrack(() => {
      reset();
      model = chosen;
      ollama = null;
      claude = null;
      void check();
    });
  });

  /** What Claude needs before it can answer. */
  const claudeSetup = $derived(backend === "claude" && claude !== null && claude !== "signed-in" ? claude : null);

  const deviceSetup = $derived(backend === "device" && device && device.stage !== "ready" ? device : null);

  /** Claude's models have names of their own, Ollama's are shown as they are. */
  function claudeLabel(m: string): string {
    const key = `chat.model.${m}` as Key;
    return key in en ? t(key) : m;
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
    if (!text || busy || deviceSetup) return;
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
      // First what is open, or the card would call everything decided. The answer counts more.
      if (turn.proposals.length) await onProposals().catch((e) => (error = String(e)));
      feed = [...feed, { kind: "assistant", text: answer, proposals: turn.proposals }];
    } catch (e) {
      if (e === CLAUDE_SIGNED_OUT) {
        // Back into the field, to send it again after the sign-in.
        claude = "signed-out";
        input = text;
        feed = feed.slice(0, -1);
      }
      else {
        error = String(e);
        void check();
      }
    } finally {
      busy = false;
      scrollDown();
      field.focus();
    }
  }

  /** The list shows the model in use until the new one is: going to Claude asks first. */
  async function changeModel(e: Event & { currentTarget: HTMLSelectElement }) {
    const list = e.currentTarget;
    const at = list.value.indexOf(":");
    const [b, m] = [list.value.slice(0, at) as AgentBackend, list.value.slice(at + 1)];
    list.value = `${backend}:${model}`;
    await onChoose(b, m);
    if (b !== backend || m !== chosen) return;
    model = m;
    void check();
  }

  function reset() {
    shownChat++;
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
</script>

<aside class={["chat", { fill }]} hidden={!shown} aria-labelledby="chat-title">
  <header>
    <strong id="chat-title">{t("chat.title")}</strong>
    {#if backend === "device"}<span class="name">{model}</span>{:else}
    <select value={`${backend}:${model}`} onchange={changeModel} disabled={busy} title={t("chat.model")} aria-label={t("chat.model")}>
      {#if local.length}
        <optgroup label={t("chat.group.local")}>
          {#each local as m (m)}<option value={`ollama:${m}`}>{m}</option>{/each}
        </optgroup>
      {/if}
      {#if claudeModels.length || backend === "claude"}
        <optgroup label={t("chat.group.claude")}>
          {#each claudeModels.length ? claudeModels : [model] as m (m)}<option value={`claude:${m}`}>{claudeLabel(m)}</option>{/each}
        </optgroup>
      {/if}
    </select>
    {/if}
    <button class={["icon-btn", { on: showHistory }]} onclick={toggleHistory} aria-pressed={showHistory} title={t("chat.history")} aria-label={t("chat.history")}><Icon name="history" /></button>
    <button class="icon-btn" onclick={reset} title={t("chat.new")} aria-label={t("chat.new")}><Icon name="plus" /></button>
  </header>
  <div class={["backend", { cloud: backend === "claude" }]}>
    <span>{t(backend === "claude" ? "chat.backend.claude" : backend === "device" ? "chat.backend.device" : "chat.backend.local")}</span>
  </div>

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
          <li class={{ current: c.id === chatId }}>
            <button class="open" onclick={() => openPast(c.id)}>
              <span class="tt">{c.title || t("common.untitledPlain")}</span>
              <span class="meta">{when(c.updated)} · {c.snippet}</span>
            </button>
            <button class="icon-btn" onclick={() => deletePast(c)} title={t("chat.deleteChat")} aria-label={t("chat.deleteChatLabel", { title: c.title })}><Icon name="trash" size={16} /></button>
          </li>
        {:else}
          <li class="muted">{query ? t("chat.noneFound") : t("chat.noneYet")}</li>
        {/each}
      </ul>
    </div>
  {/if}

  <div class={["feed", { gone: showHistory }]} bind:this={scroller} role="log" aria-live="polite" aria-label={t("chat.log")}>
    {#if feed.length === 0}
      <div class="intro">
        <p>{t(backend === "claude" ? "chat.introClaude" : backend === "device" ? "chat.introDevice" : "chat.intro1")}</p>
        <p>{t("chat.intro2")}</p>
        {#if !claudeSetup && !deviceSetup}
          <button class="example" onclick={() => send(t("chat.planPrompt"))}>{t("chat.plan")}</button>
          {#each examples as ex (ex)}
            <button class="example" onclick={() => send(t(ex))}>{t(ex)}</button>
          {/each}
        {/if}
      </div>
    {/if}
    {#each feed as f, i (`${shownChat} ${i}`)}
      {#if f.kind === "step"}
        <div class={["step", { fail: !f.step.ok }]} title={f.step.summary}>
          <Icon name={f.step.ok ? "check" : "close"} size={12} stroke={2.6} />{toolLabel(f.step.tool)}
        </div>
      {:else}
        <div class="bubble {f.kind}">
          {#if f.kind === "assistant"}<Markdown text={f.text} {onLink} />{:else}{f.text}{/if}
        </div>
        {#if cards[i]?.length}<ProposalCard proposed={cards[i]} {pending} {onApprove} {onReject} {onReview} />{/if}
      {/if}
    {/each}
    {#if busy}<div class="thinking" role="status" aria-label={t("chat.thinking")}><span></span><span></span><span></span></div>{/if}
    {#if claudeSetup}
      <ClaudeSetup status={claudeSetup} cli={claudeCli} onReady={check} />
    {/if}
    {#if deviceSetup}<DeviceSetup model={deviceSetup} onChange={check} />{/if}
    {#if cloudHidden && backend === "ollama"}<p class="note">{t(model ? "chat.ollama.cloudHidden" : "chat.ollama.cloudChosen")}</p>{/if}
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
      rows="1"
      placeholder={t("chat.placeholder")}
      aria-label={t("chat.message")}
      bind:value={input}
      bind:this={field}
      onkeydown={onKey}
      disabled={busy}
    ></textarea>
    {#if busy && backend === "device"}
      <button class="send" onclick={() => api.deviceModelStop()} title={t("chat.stop")} aria-label={t("chat.stop")}><Icon name="close" /></button>
    {:else}
    <button
      class="send"
      onclick={() => send()}
      disabled={busy || !input.trim() || !!deviceSetup}
      title={t("chat.send")}
      aria-label={t("chat.send")}
    >
      <Icon name="up" />
    </button>
    {/if}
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
  .note {
    margin: 0;
    font-size: 12.5px;
    line-height: 1.45;
    color: var(--text-soft);
  }
  .feed.gone {
    display: none;
  }
  header {
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 4px 10px 6px 14px;
  }
  header strong {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
  }
  header select {
    flex: 1;
    min-width: 0;
    font-size: 13px;
    padding: 6px 10px;
  }
  .name {
    flex: 1;
    min-width: 0;
    font-weight: 600;
  }
  .backend {
    min-height: 32px;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 0 8px 0 18px;
    font-size: 13px;
    color: var(--text-soft);
  }
  .backend span {
    flex: 1;
    min-width: 0;
  }
  .backend.cloud {
    background: var(--warn-soft);
    color: var(--text);
    font-weight: 500;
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
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 8px;
  }
  .intro p {
    margin: 0;
    max-width: 92%;
    background: var(--bg-hover);
    border-radius: 20px 20px 20px 6px;
    padding: 12px 16px;
    line-height: 1.45;
  }
  .example {
    text-align: left;
    border: 1px solid var(--line);
    background: none;
    border-radius: 14px;
    padding: 9px 14px;
    font-weight: 500;
  }
  .example:hover {
    background: var(--bg-hover);
  }
  .bubble {
    max-width: 90%;
    padding: 12px 16px;
    border-radius: 20px;
    user-select: text;
    font-size: 14.5px;
    line-height: 1.45;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .bubble.user {
    align-self: flex-end;
    background: var(--accent-soft);
    color: var(--on-accent-soft);
    border-bottom-right-radius: 6px;
  }
  .bubble.assistant {
    align-self: flex-start;
    background: var(--bg-hover);
    border-bottom-left-radius: 6px;
    white-space: normal;
  }
  .step {
    align-self: flex-start;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    font-weight: 500;
    color: var(--text-soft);
    border: 1px solid var(--line);
    border-radius: 999px;
    padding: 3px 10px;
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
    background: var(--warn-soft);
    border-radius: 20px;
    padding: 16px 18px;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 10px;
  }
  .setup p {
    margin: 0;
    line-height: 1.45;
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
    padding: 12px 14px 14px;
    align-items: flex-end;
  }
  .compose textarea {
    flex: 1;
    min-width: 0;
    min-height: 46px;
    max-height: 160px;
    border-radius: 23px;
    padding: 12px 18px;
    line-height: 1.45;
    resize: none;
    /* Grows with what is typed, where the web view can do that. */
    field-sizing: content;
  }
  /* Round send button with only a paper plane, so the text field gets the room. */
  .send {
    flex: none;
    width: 46px;
    height: 46px;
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
</style>
