<script lang="ts">
  // The Mail view: where mails come from, and the meetings found in them. This is
  // the frame with the state both share. Everything ends in the review; the mails
  // themselves are not kept (docs/INVITATIONS.md).
  import { onMount } from "svelte";
  import { api, type MailDraft, type MailStatus } from "./api";
  import { t, tn } from "./i18n/index.svelte";
  import type { Message } from "./mail/found";
  import MailFound from "./mail/MailFound.svelte";
  import MailSources from "./mail/MailSources.svelte";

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
  onMount(() => void run());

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
</script>

<div class="mail">
  <MailSources {mobile} {inboxes} {busy} error={message?.bad ? message.text : ""} {run} onFile={load} />
  <MailFound {waiting} {inboxes} bind:links bind:message {busy} {run} {refresh} {onReview} />
</div>

<style>
  .mail {
    flex: 1;
    min-width: 0;
    display: flex;
    gap: 12px;
  }
  @media (max-width: 1000px) {
    .mail {
      flex-direction: column-reverse;
      overflow-y: auto;
    }
  }
  @media (max-width: 760px) {
    .mail {
      padding: 0 0 24px;
    }
  }
</style>
