<script lang="ts">
  // Meetings that came by mail: the connected mailboxes, invitations from files,
  // and meeting links that still need a time. Everything ends in the review; the
  // mails themselves are not kept (docs/INVITATIONS.md). What stands here comes
  // from other people, so it is shown as plain text only.
  import { onMount } from "svelte";
  import { api, type MailDraft, type MailSource, type MailStatus } from "./api";
  import { fmtMinutes, fromLocalInput } from "./dates";
  import Dialog from "./Dialog.svelte";
  import { t, tn } from "./i18n/index.svelte";
  import Icon from "./Icon.svelte";
  import MomentField from "./MomentField.svelte";

  let {
    mobile = false,
    waiting,
    refresh,
    onReview,
  }: {
    /** Android: the home screen widget can list the latest mails. */
    mobile?: boolean;
    /** Proposals from mails that wait in the review. */
    waiting: number;
    refresh: () => Promise<void>;
    onReview: () => void;
  } = $props();

  const NAMES: Record<MailSource, string> = { gmail: "Gmail", outlook: "Outlook", imap: "IMAP" };
  const LENGTHS = [30, 45, 60, 90];
  let inboxes = $state<MailStatus[]>([]);
  /** Links from an imported file: only kept while this view is open. */
  let links = $state<MailDraft[]>([]);
  let message = $state<{ text: string; bad: boolean } | null>(null);
  let busy = $state(false);
  let recent = $state(false);
  let imap = $state<{ host: string; port: number; user: string; password: string } | null>(null);
  let times = $state<Record<string, { start: string; min: number }>>({});
  const timeOf = (d: MailDraft) => times[d.link] ?? { start: "", min: 60 };

  const drafts = $derived([
    ...links.map((draft) => ({ draft, source: null as MailSource | null })),
    ...inboxes.flatMap((i) => i.drafts.map((draft) => ({ draft, source: i.source as MailSource | null }))),
  ]);
  const missing = $derived((["gmail", "outlook", "imap"] as const).filter((s) => !inboxes.some((i) => i.source === s)));

  async function run(action?: () => Promise<unknown>): Promise<boolean> {
    busy = true;
    message = null;
    try {
      await action?.();
      inboxes = await api.mailStatus();
      if (mobile) recent = await api.recentMail();
      return true;
    } catch (e) {
      message = { text: String(e), bad: true };
      return false;
    } finally {
      busy = false;
    }
  }
  onMount(() => void run());

  function connect(source: MailSource) {
    if (source === "imap") imap = { host: "", port: 993, user: "", password: "" };
    else void run(() => api.mailAuthorize(source));
  }
  const imapReady = $derived(!!imap && !!imap.host.trim() && !!imap.user.trim() && !!imap.password && imap.port > 0);
  async function connectImap() {
    if (!imap || !imapReady || busy) return;
    const { host, port, user, password } = imap;
    // The password does not stay in the form, whatever happens.
    imap.password = "";
    if (await run(() => api.imapConnect(host.trim(), port, user.trim(), password))) imap = null;
  }

  async function load(file?: File) {
    if (!file) return;
    if (file.size > 2 * 1024 * 1024) {
      message = { text: t("invite.size"), bad: true };
      return;
    }
    let found: { staged: number; links: MailDraft[] } | null = null;
    if (await run(async () => (found = await api.importInvitation(Array.from(new Uint8Array(await file.arrayBuffer())))))) {
      const f = found! as { staged: number; links: MailDraft[] };
      links = f.links;
      message = { text: f.staged ? tn("mail.staged", f.staged) : f.links.length ? t("mail.needsTime") : t("invite.none"), bad: false };
    }
    await refresh();
  }

  async function propose(draft: MailDraft, source: MailSource | null) {
    const { start, min } = timeOf(draft);
    const from = fromLocalInput(start);
    if (!from) return;
    let staged = false;
    const ok = await run(async () => {
      staged = await api.scheduleInvitation(draft, from, new Date(Date.parse(from) + min * 60_000).toISOString());
      if (source) await api.mailRemove(source, draft.link);
    });
    if (ok) {
      links = links.filter((d) => d !== draft);
      delete times[draft.link];
      message = { text: staged ? tn("mail.staged", 1) : t("invite.none"), bad: false };
    }
    await refresh();
  }
  function dismiss(draft: MailDraft, source: MailSource | null) {
    if (source) void run(() => api.mailRemove(source, draft.link));
    else links = links.filter((d) => d !== draft);
  }
</script>

<div class="mail">
  <aside class="card" aria-label={t("mail.sources")}>
    <h2>{t("mail.inboxes")}</h2>
    {#each inboxes as inbox (inbox.source)}
      <div class="inbox">
        <span class="ic on"><Icon name="mail" /></span>
        <span><strong>{NAMES[inbox.source]}</strong><small>{t("mail.connected")}</small></span>
        <button class="btn text" disabled={busy} onclick={() => run(() => api.mailRemove(inbox.source, null))} aria-label={t("mail.disconnect", { name: NAMES[inbox.source] })}>{t("invite.disconnect")}</button>
      </div>
    {/each}
    {#each missing as source (source)}
      <button class="inbox add" disabled={busy} onclick={() => connect(source)}>
        <span class="ic"><Icon name="plus" /></span>
        <span><strong>{NAMES[source]}</strong><small>{t(`mail.connect.${source}`)}</small></span>
      </button>
    {/each}
    <p>{t("invite.mail")}</p>
    {#if mobile}
      <label class="recent"><span><strong>{t("mail.widget")}</strong><small>{t("invite.recent")}</small></span><input type="checkbox" class="switch" checked={recent} disabled={busy} onchange={(e) => { const on = e.currentTarget.checked; void run(() => api.recentMail(on)); }} /></label>
    {/if}
    <h2>{t("mail.file")}</h2>
    <p>{t("invite.hint")}</p>
    <label class="btn tonal pick" class:off={busy}><Icon name="inbox" size={18} />{t("mail.choose")}<input type="file" accept=".ics,.eml,text/calendar,message/rfc822" disabled={busy} onchange={(e) => { void load(e.currentTarget.files?.[0]); e.currentTarget.value = ""; }} /></label>
  </aside>

  <main class="card" aria-label={t("mail.title")}>
    <header>
      <h1>{t("mail.title")}</h1>
      {#if busy}<span class="soft" role="status">{t("mail.busy")}</span>{/if}
    </header>
    {#if message}<div class="message" class:bad={message.bad} role={message.bad ? "alert" : "status"}>{message.text}</div>{/if}
    {#if waiting}
      <button class="review" onclick={onReview}>
        <Icon name="calendarAdd" size={22} />
        <span><strong>{tn("mail.waiting", waiting)}</strong>{t("mail.waitingHint")}</span>
        <Icon name="forward" />
      </button>
    {/if}
    {#each drafts as { draft, source } (draft.link)}
      {@const when = timeOf(draft)}
      <article>
        <h3>{draft.title || t("common.untitled")}</h3>
        <p class="link">{draft.link}</p>
        {#if draft.sender}<p>{draft.sender}</p>{/if}
        {#if draft.details}<p class="details">{draft.details}</p>{/if}
        <div class="line">
          <MomentField value={when.start} label={t("invite.start")} time="10:00" onChange={(start) => (times[draft.link] = { ...when, start })} />
          <div class="line" role="radiogroup" aria-label={t("event.duration")}>
            {#each LENGTHS as min (min)}<button class="option" role="radio" aria-checked={when.min === min} class:on={when.min === min} onclick={() => (times[draft.link] = { ...when, min })}>{fmtMinutes(min)}</button>{/each}
          </div>
        </div>
        <footer>
          <small>{source ? t("mail.from", { name: NAMES[source] }) : t("mail.fromFile")}</small>
          <button class="btn text" disabled={busy} onclick={() => dismiss(draft, source)}>{t("mail.dismiss")}</button>
          <button class="btn primary" disabled={busy || !when.start} onclick={() => propose(draft, source)}>{t("invite.stage")}</button>
        </footer>
      </article>
    {/each}
    {#if !drafts.length && !waiting}
      <div class="empty"><Icon name="mail" size={36} stroke={1.4} /><p>{t(inboxes.length ? "mail.nothing" : "mail.start")}</p></div>
    {/if}
  </main>
</div>

{#if imap}
  {#snippet footer()}
    <button class="btn text" onclick={() => (imap = null)}>{t("common.cancel")}</button>
    <button class="btn primary" onclick={connectImap} disabled={busy || !imapReady}>{t("invite.connect")}</button>
  {/snippet}
  <Dialog label="IMAP" title={t("mail.imapTitle")} width={480} onClose={() => (imap = null)} onSubmit={connectImap} {footer}>
    <p class="soft">{t("mail.imapHint")}</p>
    <label class="field-row">{t("mail.server")}<input bind:value={imap.host} placeholder="imap.example.org" autocapitalize="off" spellcheck="false" /></label>
    <label class="field-row">Port (TLS)<input type="number" min="1" max="65535" bind:value={imap.port} /></label>
    <label class="field-row">{t("invite.user")}<input bind:value={imap.user} autocomplete="username" autocapitalize="off" spellcheck="false" /></label>
    <label class="field-row">{t("invite.password")}<input type="password" bind:value={imap.password} autocomplete="current-password" /></label>
    {#if message?.bad}<div class="message bad" role="alert">{message.text}</div>{/if}
  </Dialog>
{/if}

<style>
  .mail {
    flex: 1;
    min-width: 0;
    display: flex;
    gap: 12px;
  }
  .card {
    background: var(--surface);
    border-radius: var(--radius-card);
    padding: 20px;
    overflow-y: auto;
    scrollbar-width: thin;
  }
  aside {
    width: 340px;
    flex: none;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 14px;
    padding: 24px 28px;
  }
  main > :global(*) {
    width: 100%;
    max-width: 760px;
  }
  h1,
  h2,
  h3,
  p {
    margin: 0;
  }
  h1 {
    font-size: 26px;
    font-weight: 600;
    letter-spacing: -0.4px;
  }
  h2 {
    font-size: 16px;
    font-weight: 600;
  }
  h2:not(:first-child) {
    margin-top: 18px;
  }
  h3 {
    font-size: 17px;
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  p,
  .soft {
    color: var(--text-soft);
    font-size: 13px;
    line-height: 1.5;
  }
  header {
    display: flex;
    align-items: baseline;
    gap: 14px;
  }
  .inbox {
    display: flex;
    align-items: center;
    gap: 12px;
    min-height: 60px;
    width: 100%;
    border: 0;
    background: none;
    border-radius: var(--radius);
    padding: 6px 4px;
    text-align: left;
  }
  .inbox > span:nth-child(2) {
    flex: 1;
    min-width: 0;
  }
  .inbox.add:hover:not(:disabled) {
    background: var(--bg-hover);
  }
  strong {
    display: block;
    font-weight: 600;
  }
  small {
    font-size: 13px;
    color: var(--text-soft);
  }
  .ic {
    flex: none;
    width: 40px;
    height: 40px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: var(--bg-hover);
    color: var(--text-soft);
  }
  .ic.on {
    background: var(--accent-soft);
    color: var(--on-accent-soft);
  }
  .recent {
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 14px 0 4px;
  }
  .recent span {
    flex: 1;
  }
  .pick {
    align-self: flex-start;
    display: inline-flex;
    align-items: center;
    gap: 8px;
    margin-top: 8px;
    cursor: pointer;
    position: relative;
  }
  /* Reachable with the keyboard, but the label is what one sees. */
  .pick input {
    position: absolute;
    inset: 0;
    opacity: 0;
    cursor: pointer;
  }
  .pick:focus-within {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .pick.off {
    opacity: 0.5;
  }
  .message {
    background: var(--ok-soft);
    color: var(--ok);
    border-radius: var(--radius);
    padding: 12px 16px;
    overflow-wrap: anywhere;
  }
  .message.bad {
    background: var(--danger-soft);
    color: var(--danger);
  }
  .review {
    display: flex;
    align-items: center;
    gap: 14px;
    border: 0;
    border-radius: 20px;
    background: var(--accent-soft);
    color: var(--on-accent-soft);
    padding: 16px 20px;
    text-align: left;
  }
  .review span {
    flex: 1;
  }
  article {
    border: 1px solid var(--line);
    border-radius: 20px;
    padding: 18px 20px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .link {
    overflow-wrap: anywhere;
    user-select: text;
  }
  .details {
    white-space: pre-line;
    user-select: text;
    overflow-wrap: anywhere;
  }
  .line {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-start;
    gap: 8px;
  }
  .line .option {
    min-height: 44px;
  }
  footer {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }
  footer small {
    flex: 1;
  }
  .empty {
    flex: 1;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 14px;
    color: var(--text-soft);
    text-align: center;
    margin: 0 auto;
  }
  .empty p {
    max-width: 380px;
    font-size: 15px;
  }
  .field-row {
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 13px;
    font-weight: 600;
    color: var(--text-soft);
  }
  .field-row input {
    min-height: 44px;
    font-size: 15px;
    font-weight: 400;
  }
  @media (max-width: 1000px) {
    .mail {
      flex-direction: column-reverse;
      overflow-y: auto;
    }
    .card {
      overflow: visible;
      flex: none;
      width: auto;
    }
    .empty {
      padding: 32px 0;
    }
  }
  @media (max-width: 760px) {
    .mail {
      gap: 12px;
      padding: 0 0 24px;
    }
    .card {
      border-radius: 28px;
      padding: 20px;
    }
    h1 {
      display: none;
    }
    footer small {
      flex-basis: 100%;
    }
  }
</style>
