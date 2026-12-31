<script lang="ts">
  import { mailLayer } from "./mail/layers.svelte";
  // The Mail view: where mails come from, and the meetings found in them. This is
  // the frame for invitation-only access and the separately enabled client.
  import { onMount } from "svelte";
  import { api, type MailDraft, type MailSource, type MailStatus } from "./api";
  import { t, tn } from "./i18n/index.svelte";
  import type { Message } from "./mail/found";
  import MailFound from "./mail/MailFound.svelte";
  import MailSources from "./mail/MailSources.svelte";

  let {
    mobile = false,
    onTask,
    onEvent,
    waiting,
    refresh,
    onReview,
  }: {
    /** Android: the home screen widget can list the latest mails. */
    mobile?: boolean;
    onTask: (task: {title:string; notes:string}) => void;
    onEvent: (title: string, start: Date, end: Date | null, link: string) => void;
    /** Proposals from mails that wait in the review. */
    waiting: number;
    refresh: () => Promise<void>;
    onReview: () => void;
  } = $props();

  let inboxes = $state<MailStatus[]>([]);
  /** Links from an imported file: only kept while this view is open. */
  let links = $state<MailDraft[]>([]);
  let message = $state<Message | null>(null);
  let busy = $state(false);

  async function run(action?: () => Promise<unknown>): Promise<boolean> {
    busy = true;
    message = null;
    try {
      await action?.();
      inboxes = await api.mailStatus();
      return true;
    } catch (e) {
      message = { text: String(e), bad: true };
      return false;
    } finally {
      busy = false;
    }
  }
  import Dialog from "./Dialog.svelte";
  import MailClient from "./mail/MailClient.svelte";
  let active = $state<MailSource | null>(null);
  let consent = $state<MailSource | null>(null);
  const accounts = $derived(inboxes.filter(i => i.full).map(i => i.source));
  onMount(() => void run().then(ok => { if (ok && !waiting) active = accounts[0] ?? null; }));

  async function enable(source: MailSource) {
    consent = null;
    if (await run(() => api.mailEnable(source))) active = source;
  }
  async function imported(result: { staged: number; links: MailDraft[] }) {
    links = [...links, ...result.links];
    active = null;
    message = { text: result.staged ? tn("mail.staged", result.staged) : result.links.length ? t("mail.needsTime") : t("invite.none"), bad: false };
    await refresh();
    if (result.staged) onReview();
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
  mailLayer(() => !!consent, () => consent = null);
</script>

{#if consent}
  {const target = $derived(consent)}
  <Dialog label={t("client.enable")} title={t("client.enable") + " · " + target} onClose={() => consent = null}>
    <p>{t("client.consent")}</p>
    <button class="btn primary" onclick={() => enable(target)}>{t("client.enable")}</button>
  </Dialog>
{/if}
{#if active}
  <MailClient {accounts} initial={active} settings={() => active = null} onImported={imported} {onTask} {onEvent}/>
{:else}
<div class="mail">
  <MailSources select={s => active=s} enable={s => consent=s} {mobile} {inboxes} {busy} error={message?.bad ? message.text : ""} {run} onFile={load} />
  <MailFound {waiting} {inboxes} bind:links bind:message {busy} {run} {refresh} {onReview} />
</div>
{/if}

<style>
  .mail {
    flex: 1;
    min-width: 0;
    display: flex;
    gap: 12px;
  }
  @media (max-width: 1000px) {
    .mail {
      flex-direction: column;
      overflow-y: auto;
    }
  }
  @media (max-width: 760px) {
    .mail {
      padding: 0 0 24px;
    }
  }
</style>
