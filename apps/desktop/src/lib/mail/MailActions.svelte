<script lang="ts">
  import { mailLayer } from "./layers.svelte";
  import { api, type MailHeader, type MailAction, type MailFolder } from "../api";
  import Dialog from "../Dialog.svelte";
  import MomentField from "../MomentField.svelte";
  import { t } from "../i18n/index.svelte";
  import { toLocalInput, fromLocalInput, fmtDayMonth, fmtTime } from "../dates";
  import { presets, taskFromMail } from "./actions";
  let { row, folder, messageId, generation, changed, onTask }: {
    row: MailHeader; folder: MailFolder; messageId: string;
    generation: number;
    changed: (action: MailAction | "later", id: string, version: number) => void;
    onTask: (task: {title:string;notes:string}) => void;
  } = $props();
  let dialog = $state<"trash" | "later" | null>(null);
  let busy = $state(false);
  let error = $state("");
  let now = $state(new Date());
  let value = $state("");
  const at = $derived(fromLocalInput(value));
  async function apply(action: MailAction | "later") {
    if (busy) return;
    const version = generation;
    const {source,id} = row;
    busy = true;
    error = "";
    try {
      if (action === "later") {
        if (!at || Date.parse(at) <= Date.now()) return;
        await api.mailLater(source,folder,id,at);
      } else await api.mailAction(source,folder,id,action);
      dialog = null;
      changed(action,id,version);
    } catch (e) { error = String(e); } finally { busy = false; }
  }
  mailLayer(() => !!dialog, () => { if (!busy) dialog = null; });
</script>
<fieldset disabled={busy}>
  {#if folder === "inbox"}<button onclick={() => apply("archive")}>{t("client.move")}</button>{/if}
  <button onclick={() => { now = new Date(); value = toLocalInput(presets(now).tomorrow.toISOString()); dialog = "later"; }}>{t("client.later")}</button>
  <button onclick={() => onTask(taskFromMail(row,messageId))}>{t("client.task")}</button>
  <button onclick={() => apply(row.unread ? "read" : "unread")}>{t(row.unread ? "client.markRead" : "client.markUnread")}</button>
  {#if folder !== "trash"}<button onclick={() => dialog="trash"}>{t("client.delete")}</button>{/if}
</fieldset>
{#if error && !dialog}<p role="alert">{error}</p>{/if}
{#if dialog}
  {const title = $derived(t(dialog === "later" ? "client.later" : "client.confirm"))}
  <Dialog {title} label={title} onClose={() => { if (!busy) dialog=null; }}>
    <p>{row.title}</p>
    {#if dialog === "later"}
      {#each (["tonight","tomorrow","monday"] as const) as name}
        {const date = $derived(presets(now)[name])}
        {#if date > now}
          <button class="btn tonal" disabled={busy} onclick={() => value=toLocalInput(date.toISOString())}>
            {t(`client.${name}`)} · {fmtDayMonth(date)} {fmtTime(date)}
          </button>
        {/if}
      {/each}
      <MomentField {value} label={title} onChange={v => value=v}/>
      <button class="btn primary" disabled={busy || !at || Date.parse(at) <= +now} onclick={() => apply("later")}>{t("common.save")}</button>
    {:else}
      <button class="btn text" disabled={busy} onclick={() => dialog=null}>{t("common.cancel")}</button>
      <button class="btn primary" disabled={busy} onclick={() => apply("trash")}>{t("client.delete")}</button>
    {/if}
    {#if error}<p role="alert">{error}</p>{/if}
  </Dialog>
{/if}
<style>
  fieldset { display:flex; border:0; gap:4px; padding:6px 0; min-width:0; flex-wrap:wrap; flex:none }
  fieldset button { flex:none; font:inherit; font-size:14px; cursor:pointer; padding:10px; border:none; color:var(--text); background:var(--bg-soft); border-radius:14px }
  .btn { margin:6px 0 }
  p { overflow-wrap:anywhere }
</style>
