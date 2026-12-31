<script lang="ts">
  import { mailLayer } from "./layers.svelte";
  // Where meetings come from: the connected mailboxes, and files. Each
  // with a consent of its own (docs/INVITATIONS.md).
  import type { MailSource, MailStatus } from "../api";
  import { onMount } from "svelte";
  import { api } from "../api";
  import Dialog from "../Dialog.svelte";
  import { t } from "../i18n/index.svelte";
  import Icon from "../Icon.svelte";
  import { NAMES } from "./found";

  let {
    select, enable,
    mobile,
    inboxes,
    busy,
    error,
    run,
    onFile,
  }: {
    /** Android: the home screen widget can list the latest mails. */
    select: (source: MailSource) => void;
    enable: (source: MailSource) => void;
    mobile: boolean;
    inboxes: MailStatus[];
    busy: boolean;
    /** What went wrong last, also shown in the form it belongs to. */
    error: string;
    /** Does it, then reads the mailboxes again; false if it failed. */
    run: (action?: () => Promise<unknown>) => Promise<boolean>;
    onFile: (file?: File) => void;
  } = $props();

  let imap = $state<{ host: string; port: number; user: string; password: string } | null>(null);
  let recent = $state(false);
  onMount(async () => {
    if (mobile) recent = await api.recentMail().catch(() => false);
  });
  async function showRecent(on: boolean) {
    await run(async () => (recent = await api.recentMail(on)));
  }
  const missing = $derived((["gmail", "outlook", "imap"] as const).filter((s) => !inboxes.some((i) => i.source === s)));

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
  mailLayer(() => !!imap, () => imap = null);
</script>

<aside class="card" aria-label={t("mail.sources")}>
  <h2>{t("mail.inboxes")}</h2>
  {#each inboxes as inbox (inbox.source)}
    <div class="inbox">
      <span class="ic on"><Icon name="mail" /></span>
      <span><strong>{NAMES[inbox.source]}</strong><small>{inbox.full ? t("client.full") : t("mail.connected")}</small></span>
      <button class="btn text" disabled={busy} onclick={() => run(() => api.mailRemove(inbox.source, null))} aria-label={t("mail.disconnect", { name: NAMES[inbox.source] })}>{t("invite.disconnect")}</button>
    </div>
    <button class="btn tonal" disabled={busy} onclick={() => inbox.full ? select(inbox.source) : enable(inbox.source)}>{inbox.full ? t("client.inbox") : t("client.enable")}</button>
  {/each}
  {#each missing as source (source)}
    <button class="inbox add" disabled={busy} onclick={() => connect(source)}>
      <span class="ic"><Icon name="plus" /></span>
      <span><strong>{NAMES[source]}</strong><small>{t(`mail.connect.${source}`)}</small></span>
    </button>
    {#if source !== "imap"}
      <button class="btn tonal" disabled={busy} onclick={() => enable(source)}>{t("client.enable")} · {NAMES[source]}</button>
    {/if}
  {/each}
  <p>{t("invite.mail")}</p>
  {#if mobile}
    <label class="recent"><span><strong>{t("mail.widget")}</strong><small>{t("invite.recent")}</small></span><input type="checkbox" class="switch" checked={recent} disabled={busy} onchange={async (e) => { const box = e.currentTarget; await showRecent(box.checked); box.checked = recent; }} /></label>
  {/if}
  <h2>{t("mail.file")}</h2>
  <p>{t("invite.hint")}</p>
  <label class={["btn tonal pick", { off: busy }]}><Icon name="inbox" size={18} />{t("mail.choose")}<input type="file" accept=".ics,.eml,text/calendar,message/rfc822" disabled={busy} onchange={(e) => { onFile(e.currentTarget.files?.[0]); e.currentTarget.value = ""; }} /></label>
</aside>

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
    {#if error}<div class="message" role="alert">{error}</div>{/if}
  </Dialog>
{/if}

<style>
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
  h2,
  p {
    margin: 0;
  }
  h2 {
    font-size: 16px;
    font-weight: 600;
  }
  h2:not(:first-child) {
    margin-top: 18px;
  }
  p,
  .soft {
    color: var(--text-soft);
    font-size: 13px;
    line-height: 1.5;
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
    background: var(--danger-soft);
    color: var(--danger);
    border-radius: var(--radius);
    padding: 12px 16px;
    overflow-wrap: anywhere;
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
    .card {
      overflow: visible;
      flex: none;
      width: auto;
    }
  }
  @media (max-width: 760px) {
    .card {
      border-radius: 28px;
      padding: 20px;
    }
  }
</style>
