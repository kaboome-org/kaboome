<script lang="ts">
  // The coming days as a list: what is on, one day below the other.
  import type { CalItem } from "../api";
  import { accountLabel, accountStyle } from "../accounts.svelte";
  import { addDays, fmtDayMonth, fmtTime, fmtWeekday, sameDay, startOfDay } from "../dates";
  import { t } from "../i18n/index.svelte";
  import Icon from "../Icon.svelte";
  import { CHECK_LABEL, actions, entriesOn, isFocus } from "./entries";
  import type { ViewProps } from "./types";

  let { start, days: count, items, highlight = null, onSelect, onCreate, onPlay, onCheck }: ViewProps = $props();

  let now = $state(new Date());
  $effect(() => {
    const timer = setInterval(() => (now = new Date()), 30_000);
    return () => clearInterval(timer);
  });

  /** Days with entries; today is always there. */
  const days = $derived(
    Array.from({ length: count }, (_, i) => addDays(startOfDay(start), i))
      .map((day) => ({ day, entries: entriesOn(items, day) }))
      .filter((d) => d.entries.length || sameDay(d.day, now)),
  );

  function when(i: CalItem, day: Date): string {
    if (i.all_day) return t("agenda.allDay");
    const [s, e] = [new Date(i.start), new Date(i.end)];
    // Over midnight: name the day of the other end.
    return `${sameDay(s, day) ? "" : fmtDayMonth(s) + " "}${fmtTime(s)} – ${sameDay(e, day) || +e === +addDays(day, 1) ? "" : fmtDayMonth(e) + " "}${fmtTime(e)}`;
  }
  const rect = (e: Event) => (e.currentTarget as HTMLElement).getBoundingClientRect();
</script>

<div class="agenda" role="region" aria-label={t("agenda.label", { from: fmtDayMonth(start), to: fmtDayMonth(addDays(start, count - 1)) })}>
  {#each days as d (d.day.getTime())}
    <section aria-label={fmtDayMonth(d.day)}>
      <button class="date" class:today={sameDay(d.day, now)} onclick={() => onCreate(d.day, true)} aria-label={t("strip.dayHead", { day: fmtDayMonth(d.day), today: sameDay(d.day, now) ? t("strip.today") : "" })} title={t("strip.newAllDay")}>
        <span class="wd" aria-hidden="true">{fmtWeekday(d.day)}</span>
        <span class="num" aria-hidden="true">{d.day.getDate()}</span>
      </button>
      <ul>
        {#each d.entries as i (i.uid + i.start)}
          {@const a = actions(i, new Date(i.start), now)}
          <li
            class="{i.kind} {i.status}"
            class:past={Date.parse(i.end) < now.getTime() && i.status !== "running"}
            class:free={i.kind === "event" && !i.busy}
            class:highlight={highlight !== null && (i.uid === highlight || i.task_uid === highlight)}
            style={accountStyle(i.account)}
          >
            <button class="entry" onclick={(e) => onSelect(i, rect(e))}>
              <span class="title">{i.title || t("common.untitled")}{#if i.fixed}<span class="lock" role="img" aria-label={t("card.fixed")}><Icon name="lock" size={13} stroke={2.2} /></span>{/if}</span>
              <span class="sub">{when(i, d.day)}{i.location ? ` · ${i.location}` : ""}{isFocus(i) || i.kind === "state" ? "" : ` · ${accountLabel(i.account)}`}</span>
            </button>
            {#if a.play}
              <button class="act" onclick={(e) => onPlay(i, rect(e))} aria-label={t(a.play === "start" ? "work.startLabel" : "work.pauseLabel", { title: i.title })}><Icon name={a.play === "start" ? "play" : "pause"} size={18} /></button>
            {/if}
            {#if a.check}
              <button class="act" class:on={a.check === "uncheck"} aria-pressed={a.check === "uncheck" ? true : undefined} onclick={(e) => onCheck(i, new Date(i.start), rect(e))} aria-label={t(CHECK_LABEL[a.check], { title: i.title })}><Icon name="check" size={18} stroke={2.4} /></button>
            {/if}
          </li>
        {:else}
          <li class="none">{t("agenda.nothing")}</li>
        {/each}
      </ul>
    </section>
  {/each}
</div>

<style>
  .title .lock {
    display: inline-flex;
    vertical-align: -1px;
    margin-left: 6px;
    color: var(--text-soft);
  }
  .agenda {
    height: 100%;
    overflow-y: auto;
    padding: 4px 20px 24px;
  }
  section {
    display: flex;
    gap: 16px;
    max-width: 860px;
    margin: 0 auto;
    padding: 12px 0;
  }
  section + section {
    border-top: 1px solid var(--line);
  }
  .date {
    flex: none;
    width: 48px;
    align-self: flex-start;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 2px;
    border: 0;
    background: none;
    padding: 0;
  }
  .wd {
    font-size: 12px;
    font-weight: 600;
    color: var(--text-soft);
  }
  .num {
    width: 40px;
    height: 40px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    font-size: 19px;
    font-weight: 600;
  }
  .date:hover .num {
    background: var(--bg-hover);
  }
  .today .wd {
    color: var(--accent);
  }
  .today .num,
  .today:hover .num {
    background: var(--accent);
    color: var(--on-accent);
  }
  ul {
    flex: 1;
    min-width: 0;
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  li {
    --fill: color-mix(in srgb, var(--acc) var(--tint), var(--surface));
    display: flex;
    align-items: center;
    min-height: 56px;
    border-radius: 16px;
    background: var(--fill);
    color: color-mix(in srgb, var(--acc) var(--ink), var(--text));
    padding-right: 6px;
  }
  .entry {
    flex: 1;
    min-width: 0;
    border: 0;
    background: none;
    text-align: left;
    padding: 9px 16px;
    border-radius: inherit;
  }
  .title {
    display: block;
    font-weight: 600;
    font-size: 15px;
    overflow-wrap: anywhere;
  }
  .sub {
    font-size: 13px;
  }
  li.block {
    background: var(--task-free-bg);
    color: var(--task-free-text);
  }
  li.block.running {
    background: var(--accent);
    color: var(--on-accent);
  }
  li.state {
    background: var(--state-bg);
    color: var(--state-text);
    min-height: 44px;
  }
  li.free {
    background: none;
    box-shadow: inset 0 0 0 1.5px var(--line);
    color: var(--text);
  }
  li.block.missed {
    background: none;
    border: 1.5px dashed var(--text-soft);
    color: var(--text-soft);
  }
  li.past.past {
    filter: var(--past);
    color: var(--text);
  }
  li.none {
    background: none;
    color: var(--text-soft);
  }
  li.highlight {
    box-shadow: 0 0 0 3px var(--accent);
  }
  .act {
    flex: none;
    width: 40px;
    height: 40px;
    border: 0;
    border-radius: 50%;
    background: none;
    display: grid;
    place-items: center;
  }
  .act:hover,
  .act.on {
    background: color-mix(in srgb, currentColor 14%, transparent);
  }
  @media (max-width: 760px) {
    .agenda {
      padding: 0 16px 100px;
    }
  }
</style>
