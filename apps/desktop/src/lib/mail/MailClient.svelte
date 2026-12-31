<script lang="ts">
  import { mailLayer } from "./layers.svelte";
  import { onMount } from "svelte";
  import { api, type MailSource, type MailFolder, type MailHeader, type Letter, type MailDraft } from "../api";
  import { t } from "../i18n/index.svelte";
  import MailActions from "./MailActions.svelte";
  import Dialog from "../Dialog.svelte";
  import type { MailAction, MailReminder } from "../api";
  import MailComposer from "./MailComposer.svelte";
  import MailList from "./MailList.svelte";
  import MailReader from "./MailReader.svelte";

  let { accounts, initial, settings, onImported, onTask, onEvent }: {
    accounts: MailSource[]; initial: MailSource; settings: () => void;
    onImported: (result: { staged: number; links: MailDraft[] }) => Promise<void>;
    onTask: (task: {title:string; notes:string}) => void;
    onEvent: (title: string, start: Date, end: Date | null, link: string) => void;
  } = $props();
  const names = { gmail: "Gmail", outlook: "Outlook", imap: "IMAP" };
  const folders = ["inbox","sent","archive","trash"] as const;
  let source = $state<MailSource>("gmail");
  let folder = $state<MailFolder>("inbox");
  let rows = $state<MailHeader[]>([]);
  let row = $state<MailHeader | null>(null);
  let letter = $state<Letter | null>(null);
  let error = $state("");
  let more = $state(false);
  let busy = $state(false);
  let reading = $state(false);
  let draft = $state<{to: string; subject: string; reply: [MailFolder,string] | null} | null>(null);
  let sent = $state(false);
  function compose(reply = false) {
    sent = false;
    draft = reply && row && letter
      ? {to: letter.reply, subject: row.title.replace(/^(re: *)?/i, "Re: "), reply: [folder,row.id]}
      : {to:"",subject:"",reply:null};
  }
  let reminders = $state<MailReminder[] | null>(null);
  async function showReminders() {
    try { reminders = (await api.mailReminders()).filter(r => r.header.source === source); }
    catch (e) { error = String(e); }
  }
  async function dismiss(key: string) {
    try { await api.ackReminder("mail:"+key,key); await showReminders(); }
    catch (e) { reminders = null; error = String(e); }
  }
  function changed(action: MailAction | "later", id: string, version: number) {
    if (generation !== version) return;
    if (action === "later") { void showReminders(); return; }
    if (action === "trash" || action === "archive") {
      if (row?.id === id) back();
      rows = rows.filter(r => r.id !== id);
    } else {
      const current = rows.find(r => r.id === id);
      if (current) current.unread = action === "unread";
    }
  }
  let generation = $state(0);
  let request = 0;

  function back() {
    request++;
    reading = false;
    row = null;
    letter = null;
  }

  async function load(next: MailFolder, append = false) {
    const current = ++generation;
    busy = true;
    error = "";
    if (!append) {
      back();
      folder = next;
      rows = [];
      more = false;
    }
    try {
      if (!append) {
        const cache = await api.mailList(source, folder);
        if (current !== generation) return;
        rows = cache.rows;
        more = !!cache.next;
      }
      const page = await api.mailList(source, folder, true, append);
      if (current !== generation) return;
      rows = page.rows;
      more = !!page.next;
      if (row && !rows.some(r => r.id === row?.id)) back();
    } catch (e) {
      if (current === generation) error = String(e) + (rows.length ? " " + t("client.cached") : "");
    } finally {
      if (current === generation) busy = false;
    }
  }
  onMount(() => {
    source = initial;
    void load("inbox");
    return () => { generation++; request++; };
  });

  async function select(item: MailHeader) {
    const current = ++request;
    row = item;
    letter = null;
    reading = true;
    error = "";
    try {
      const result = await api.mailRead(source, folder, item.id);
      if (current === request) letter = result;
    } catch (e) {
      if (current === request) error = String(e);
    } finally {
      if (current === request) reading = false;
    }
  }
  async function propose() {
    if (!row || busy) return;
    busy = true;
    try {
      await onImported(await api.mailPropose(source, folder, row.id));
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }
  mailLayer(() => !!row, () => back());
  mailLayer(() => !!reminders, () => reminders = null);
</script>

<div class={["client", { opened: !!row }]}>
  <aside>
    <button class="btn primary" onclick={() => compose()}>{t("client.write")}</button>
    <select aria-label={t("mail.inboxes")} value={source} onchange={e => { source = e.currentTarget.value as MailSource; void load("inbox"); }}>
      {#each accounts as account}<option value={account}>{names[account]}</option>{/each}
    </select>
    {#each folders as f}
      <button class={{ active: folder === f }} onclick={() => load(f)}>{t(`client.${f}`)}</button>
    {/each}
    <button onclick={showReminders}>{t("client.reminders")}</button>
    <button onclick={settings}>{t("client.settings")}</button>
  </aside>
  <section>
    <header><h2>{t(`client.${folder}`)}</h2><button class="btn text" disabled={busy} onclick={() => load(folder)}>{busy ? t("mail.busy") : t("client.refresh")}</button></header>
    {#if error && !row}<p role="alert">{error}</p>{/if}
    <MailList {rows} selected={row?.id} {busy} {more} onMore={() => load(folder,true)} onSelect={select} />
  </section>
  <main>
    {#if error && row}<p role="alert">{error}</p>{/if}
    {#if sent}<p role="status">{t("client.sentOk")}</p>{/if}
    {#if letter}<button class="btn tonal" onclick={() => compose(true)}>{t("client.reply")}</button>{/if}
    {#if row && letter && !busy}
      {#key row.id}
        <MailActions {row} {folder} messageId={letter.message_id} {onTask} {generation} {changed}/>
      {/key}
    {/if}
    {#if reading}<p role="status">{t("mail.busy")}</p>{/if}
    {#if row}
      <MailReader {busy} {row} {letter} {back} {propose} {onEvent}/>
    {:else}
      <p class="placeholder">{t("client.choose")}</p>
    {/if}
  </main>
</div>

{#if draft}
  <MailComposer {source} {draft} close={ok => { draft = null; sent = ok; }}/>
{/if}

{#if reminders}
  <Dialog label={t("client.reminders")} title={t("client.reminders")} onClose={() => reminders=null}>
    {#each reminders as r (r.key)}
      <p>{r.header.title} {#if !r.header.id}({t("client.detached")}){/if} · {new Date(r.at).toLocaleString()}</p>
      <button class="btn text" onclick={() => dismiss(r.key)}>{t("client.dismiss")}</button>
    {:else}<p>{t("client.empty")}</p>{/each}
  </Dialog>
{/if}

<style>
  .client { flex:1; min-width:0; min-height:0; display:grid; grid-template-columns: minmax(160px, 18%) minmax(280px, 32%) 1fr; gap:12px }
  section,main,aside { min-width:0; min-height:0; display:flex; flex-direction:column; background:var(--surface); padding:14px; border-radius:var(--radius-card) }
  aside { gap:6px; overflow:auto }
  aside button,select { color:inherit; font:inherit; border:0; border-radius:16px; padding:12px; background:none; cursor:pointer; text-align:left }
  select { background:var(--bg-soft); font-weight:600 }
  aside button:hover { background:var(--bg-hover) }
  aside .active { background:var(--accent-soft); color:var(--on-accent-soft); font-weight:600 }
  header { display:flex; align-items:center; justify-content:space-between; margin:0 6px 12px }
  h2 { font-size:21px; margin:0 }
  p { color:var(--text-soft); margin:10px; overflow-wrap:anywhere }
  .placeholder { margin:auto }
  @media (max-width:950px) {
    .client { grid-template-columns: minmax(270px,38%) 1fr; grid-template-rows:auto minmax(0,1fr) }
    aside { grid-column:1/-1; flex-direction:row; white-space:nowrap; padding:6px }
    aside button,select { flex:none; padding:9px 12px }
  }
  @media (max-width:700px) {
    .client { display:flex; flex-direction:column; gap:6px }
    section,main { flex:1; padding:10px }
    .opened aside,.opened section,.client:not(.opened) main { display:none }
  }
</style>
