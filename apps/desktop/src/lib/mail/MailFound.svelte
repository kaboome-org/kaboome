<script lang="ts">
  // Meetings found in mails and files: what waits in the review, and links that
  // still need a time. It comes from other people, so it is shown as plain text only.
  import { api, type MailDraft, type MailStatus } from "../api";
  import { fmtMinutes, fromLocalInput } from "../dates";
  import { t, tn } from "../i18n/index.svelte";
  import Icon from "../Icon.svelte";
  import MomentField from "../MomentField.svelte";
  import { foundLinks, NAMES, type Found, type Message } from "./found";

  let {
    waiting,
    inboxes,
    links = $bindable(),
    message = $bindable(),
    busy,
    run,
    refresh,
    onReview,
  }: {
    /** Proposals from mails that wait in the review. */
    waiting: number;
    inboxes: MailStatus[];
    /** Links from an imported file. */
    links: MailDraft[];
    message: Message | null;
    busy: boolean;
    /** Does it, then reads the mailboxes again; false if it failed. */
    run: (action?: () => Promise<unknown>) => Promise<boolean>;
    refresh: () => Promise<void>;
    onReview: () => void;
  } = $props();

  const LENGTHS = [30, 45, 60, 90];
  let times = $state<Record<string, { start: string; min: number }>>({});
  const timeOf = (d: MailDraft) => times[d.link] ?? { start: "", min: 60 };

  const drafts = $derived(foundLinks(links, inboxes));

  /** Out of every mailbox it was found in, or it would come back from the next. */
  async function forget({ draft, sources }: Found) {
    for (const source of sources) await api.mailRemove(source, draft.link);
    links = links.filter((d) => d.link !== draft.link);
  }
  async function propose(found: Found) {
    const { draft } = found;
    const { start, min } = timeOf(draft);
    const from = fromLocalInput(start);
    if (!from) return;
    let staged = false;
    const ok = await run(async () => {
      staged = await api.scheduleInvitation(draft, from, new Date(Date.parse(from) + min * 60_000).toISOString());
      await forget(found);
    });
    if (ok) {
      delete times[draft.link];
      message = { text: staged ? tn("mail.staged", 1) : t("invite.none"), bad: false };
    }
    await refresh();
  }
</script>

<main class="card" aria-label={t("mail.title")}>
  <header>
    <h1>{t("mail.title")}</h1>
    {#if busy}<span class="soft" role="status">{t("mail.busy")}</span>{/if}
  </header>
  {#if message}<div class={["message", { bad: message.bad }]} role={message.bad ? "alert" : "status"}>{message.text}</div>{/if}
  {#if waiting}
    <button class="review" onclick={onReview}>
      <Icon name="calendarAdd" size={22} />
      <span><strong>{tn("mail.waiting", waiting)}</strong>{t("mail.waitingHint")}</span>
      <Icon name="forward" />
    </button>
  {/if}
  {#each drafts as found (found.draft.link)}
    {const { draft, sources } = $derived(found)}
    {const when = $derived(timeOf(draft))}
    <article>
      <h3>{draft.title || t("common.untitled")}</h3>
      <p class="link">{draft.link}</p>
      {#if draft.sender}<p>{draft.sender}</p>{/if}
      {#if draft.details}<p class="details">{draft.details}</p>{/if}
      <div class="line">
        <MomentField value={when.start} label={t("invite.start")} time="10:00" onChange={(start) => (times[draft.link] = { ...when, start })} />
        <div class="line" role="radiogroup" aria-label={t("event.duration")}>
          {#each LENGTHS as min (min)}<button class={["option", { on: when.min === min }]} role="radio" aria-checked={when.min === min} onclick={() => (times[draft.link] = { ...when, min })}>{fmtMinutes(min)}</button>{/each}
        </div>
      </div>
      <footer>
        <small>{sources.length ? t("mail.from", { name: sources.map((s) => NAMES[s]).join(", ") }) : t("mail.fromFile")}</small>
        <button class="btn text" disabled={busy} onclick={() => run(() => forget(found))}>{t("mail.dismiss")}</button>
        <button class="btn primary" disabled={busy || !when.start} onclick={() => propose(found)}>{t("invite.stage")}</button>
      </footer>
    </article>
  {/each}
  {#if !drafts.length && !waiting}
    <div class="empty"><Icon name="mail" size={36} stroke={1.4} /><p>{t(inboxes.length ? "mail.nothing" : "mail.start")}</p></div>
  {/if}
</main>

<style>
  .card {
    background: var(--surface);
    border-radius: var(--radius-card);
    padding: 20px;
    overflow-y: auto;
    scrollbar-width: thin;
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
  h3,
  p {
    margin: 0;
  }
  h1 {
    font-size: 26px;
    font-weight: 600;
    letter-spacing: -0.4px;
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
  strong {
    display: block;
    font-weight: 600;
  }
  small {
    font-size: 13px;
    color: var(--text-soft);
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
  @media (max-width: 1000px) {
    .card {
      overflow: visible;
      flex: none;
      width: auto;
      /* Before the mailboxes. Not by column-reverse: that starts scrolled to the end. */
      order: -1;
    }
    .empty {
      padding: 32px 0;
    }
  }
  @media (max-width: 760px) {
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
