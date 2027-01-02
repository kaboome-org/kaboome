<!-- What the user has to hear or decide about meetings that schedule themselves. Each line stays
     until it is answered; an answer reaches the other devices with the next sync. -->
<script lang="ts">
  import { parseDay, type Meeting, type MeetingWeek } from "./api";
  import { fmtDayMonth, fmtTime } from "./dates";
  import Icon from "./Icon.svelte";
  import { t } from "./i18n/index.svelte";
  import { notices } from "./meetings";

  let {
    meetings,
    onAnswer,
    onOpen,
    onChoose,
  }: {
    meetings: Meeting[];
    onAnswer: (event: string, reply: "told" | "stay" | "skip") => Promise<void>;
    /** Opens the event, to move it by hand. */
    onOpen: (event: string) => void;
    /** A time of the user's own for a skipped week. */
    onChoose: (meeting: Meeting, week: MeetingWeek) => void;
  } = $props();

  const list = $derived(notices(meetings));
  let busy = $state(false);
  async function answer(event: string, reply: "told" | "stay" | "skip") {
    busy = true;
    try {
      await onAnswer(event, reply);
    } finally {
      busy = false;
    }
  }
</script>

{#each list as { meeting, week } (week.event)}
  <section class={["meeting", { ask: !!week.question }]} role="alert">
    <strong><Icon name="people" />{meeting.title}</strong>
    {#if week.question && week.start}
      <span>{t(`meeting.question.${week.question}`, { day: fmtDayMonth(new Date(week.start)), time: fmtTime(new Date(week.start)) })}</span>
      <span class="picks">
        <button class="btn small primary" onclick={() => onOpen(week.event)} disabled={busy}>{t("meeting.move")}</button>
        <button class="btn small" onclick={() => answer(week.event, "skip")} disabled={busy}>{t("meeting.skip")}</button>
        <button class="btn small" onclick={() => answer(week.event, "stay")} disabled={busy}>{t("meeting.stay")}</button>
      </span>
    {:else}
      <span>{t(week.skipped === "too_often" ? "meeting.skippedOften" : "meeting.skipped", { day: fmtDayMonth(parseDay(week.monday)) })}</span>
      <span class="picks">
        <button class="btn small primary" onclick={() => answer(week.event, "told")} disabled={busy}>{t("meeting.gotIt")}</button>
        <button class="btn small" onclick={() => onChoose(meeting, week)} disabled={busy}>{t("meeting.choose")}</button>
      </span>
    {/if}
  </section>
{/each}

<style>
  .meeting {
    flex: none;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 12px;
    margin: 0 12px 12px;
    padding: 10px 10px 10px 18px;
    border-radius: 20px;
    background: var(--accent-soft);
    color: var(--on-accent-soft);
  }
  .ask {
    background: var(--danger-soft);
    color: var(--danger);
  }
  strong {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-weight: 600;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  span {
    flex: 1 1 240px;
  }
  .picks {
    flex: 0 1 auto;
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .btn:not(.primary) {
    color: var(--text);
  }
  @media (max-width: 760px) {
    .btn {
      min-height: 44px;
    }
  }
</style>
