<script lang="ts">
  import { api, type Letter, type MailHeader } from "../api";
  import { fmtDayMonth, fmtTime } from "../dates";
  import { t } from "../i18n/index.svelte";
  import { recognize } from "../recognize";
  import Icon from "../Icon.svelte";
  let { busy, row, letter, back, propose, onEvent }: { busy: boolean; row: MailHeader; letter: Letter | null;
    back: () => void; propose: () => void; onEvent: (title: string, start: Date, end: Date | null, link: string) => void } = $props();
  const detected = $derived(letter && !letter.calendar ? recognize(row.title + " " + letter.text.slice(0, 1200), new Date()) : null);
  const time = (day: Date, minutes: number) => { const d = new Date(day); d.setMinutes(minutes); return d; };
  const at = $derived(new Date(row.at));
</script>

<div class="bar"><button class="btn text" onclick={back}><Icon name="back" />{t("common.back")}</button></div>
<article>
  <h2>{row.title || t("common.untitled")}</h2>
  <strong>{row.sender}</strong>
  <div class="date">{fmtDayMonth(at)} · {fmtTime(at)}</div>
  {#if letter}
    {#if letter.calendar || letter.meeting || (detected?.day && detected.start != null)}
      <section>
        <strong><Icon name="calendarAdd"/>{letter.calendar ? t("client.ics") : detected?.day ? t("client.found") : t("client.meeting")}</strong>
        {#if letter.calendar}
          <button class="btn primary" disabled={busy} onclick={propose}>{t("client.propose")}</button>
        {:else if detected?.day && detected.start != null}
          {const begin = $derived(time(detected.day, detected.start))}
          {const end = $derived(detected.end == null ? null : time(detected.day, detected.end))}
          <span>{fmtDayMonth(begin)} · {fmtTime(begin)}{end ? " – " + fmtTime(end) : ""}</span>
          <button class="btn tonal" onclick={() => onEvent(row.title, begin, end, letter?.meeting ?? "")}>{t("client.event")}</button>
        {/if}
        {#if letter.meeting}
          {const url = $derived(letter.meeting)}
          <button class="btn tonal" onclick={() => api.openUrl(url)}>{t("client.join")}</button>
        {/if}
      </section>
    {/if}
    <div class="body">{letter.text}</div>
    {#if letter.truncated}<p>{t("client.limited")}</p>{/if}
  {/if}
</article>
<style>
  .bar,section,strong { display:flex; align-items:center; gap:10px; flex-wrap:wrap }
  article { overflow:auto; min-height:0; flex:1; padding:0 14px 16px; overflow-wrap:anywhere; user-select:text }
  h2 { font-size:24px; line-height:1.2; margin:18px 0 }
  .date { font-size:13px; color:var(--text-soft); margin:4px 0 22px }
  section { padding:16px; background:var(--accent-soft); color:var(--on-accent-soft); border-radius:20px; margin-bottom:18px }
  section strong { flex-basis:100% }
  .body { white-space:pre-wrap; font-size:15px; line-height:1.65 }
</style>
