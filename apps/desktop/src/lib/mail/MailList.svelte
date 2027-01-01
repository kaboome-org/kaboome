<script lang="ts">
  import type { MailHeader } from "../api";
  import { fmtDayMonth, fmtTime, sameDay } from "../dates";
  import { t } from "../i18n/index.svelte";
  import Icon from "../Icon.svelte";

  let { rows, selected, busy, more, onMore, onSelect }: {
    rows: MailHeader[]; selected?: string; busy: boolean; more: boolean;
    onMore: () => void; onSelect: (row: MailHeader) => void;
  } = $props();
  let query = $state("");
  let unread = $state(false);
  const matches = $derived(rows.filter((r) => (!unread || r.unread) &&
    (r.sender + " " + r.title).toLocaleLowerCase().includes(query.trim().toLocaleLowerCase())));
</script>

<div class="tools">
  <label><Icon name="search" size={18}/><input type="search" bind:value={query} placeholder={t("client.search")} aria-label={t("client.search")} /></label>
  <div class="filters">
    <button class={{ on: !unread }} aria-pressed={!unread} onclick={() => unread = false}>{t("client.all")}</button>
    <button class={{ on: unread }} aria-pressed={unread} onclick={() => unread = true}>{t("client.unread")} · {rows.filter(r => r.unread).length}</button>
  </div>
</div>
<div class="messages">
  {#each matches as r, i (r.id)}
    {const at = $derived(new Date(r.at))}
    {#if !i || !sameDay(at, new Date(matches[i-1].at))}<h3>{fmtDayMonth(at)}</h3>{/if}
    <button class={["row", { selected: r.id === selected, unread: r.unread }]} onclick={() => onSelect(r)}>
      <span class="avatar" aria-hidden="true">{r.sender.replace(/^[^\p{L}\p{N}]+/u, "").slice(0, 1).toUpperCase() || "@"}</span>
      <span class="summary"><span class="sender">{r.sender}</span><span>{r.title || t("common.untitled")}</span></span>
      <span class="when">{fmtTime(at)}{#if r.unread}<span class="dot" aria-label={t("client.unread")}>●</span>{/if}</span>
    </button>
  {:else}
    <p>{busy ? t("mail.busy") : t("client.empty")}</p>
  {/each}
  {#if more}<button class="btn text" disabled={busy} onclick={onMore}>{t("client.more")}</button>{/if}
</div>

<style>
  .tools { display: grid; gap: 12px; margin: 0 6px 6px; }
  label,.filters,.row { display:flex; align-items:center; gap:10px }
  label { background:var(--bg-soft); border-radius:24px; padding:0 14px; color:var(--text-soft) }
  input { flex:1; min-width:0; border:none; background:none; padding:10px 0; color:var(--text); font:inherit }
  button { color:inherit; border:0; background:none; font:inherit; cursor:pointer }
  .filters button { padding:7px 14px; border-radius:24px; font-size:13px; font-weight:600 }
  .filters .on,.selected { background:var(--accent-soft); color:var(--on-accent-soft) }
  .messages { overflow:auto; min-height:0; flex:1 }
  h3,p { color:var(--text-soft); font-size:13px; margin:14px 10px 6px }
  .row { width:100%; text-align:left; border-radius:16px; padding:14px 10px }
  .row:hover:not(.selected) { background:var(--bg-hover) }
  .avatar { width:38px; height:38px; flex:none; border-radius:50%; display:grid; place-items:center; background:var(--accent-soft); color:var(--accent); font-weight:700 }
  .selected .avatar { background:var(--surface) }
  .summary { flex:1; min-width:0; font-size:14px; display:grid; gap:4px }
  .summary span { white-space:nowrap; text-overflow:ellipsis; overflow:hidden }
  .sender { font-weight:600; font-size:15px }
  .unread .summary { font-weight:700 }
  .when { align-self:stretch; display:grid; text-align:right; color:var(--text-soft); font-size:12px }
  .dot { color:var(--accent) }
</style>
