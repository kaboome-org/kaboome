<script lang="ts">
  import { onMount } from "svelte";
  import { api, type MailSource, type MailFolder } from "../api";
  import { t } from "../i18n/index.svelte";
  import Dialog from "../Dialog.svelte";
  import { mailLayer } from "./layers.svelte";
  import { weekdayName } from "../rrule";
  import { freeSlots, slotText, type Availability } from "./free";

  let { source, draft, close }: {
    source: MailSource; draft: { to: string; subject: string; reply: [MailFolder, string] | null };
    close: (sent: boolean) => void;
  } = $props();
  let text = $state("");
  let busy = $state(false);
  let error = $state("");
  let smtp = $state(false);
  let ready = $state(false);
  let discard = $state(false);
  let config = $state({host:"",port:465,user:"",password:"",from:"",starttls:false});
  let options = $state<string[] | null>(null);
  let chosen = $state<string[]>([]);
  const title = $derived(t(draft.reply ? "client.reply" : "client.write"));
  async function run(action: () => Promise<void>) {
    if (busy) return;
    busy = true;
    error = "";
    try { await action(); } catch (e) { error = String(e); } finally { busy = false; }
  }
  onMount(() => void run(async () => {
    ready = source !== "imap" || await api.mailSmtpReady();
    smtp = !ready;
  }));
  function save() {
    void run(async () => {
      try { await api.mailSmtp(config); } finally { config.password = ""; }
      ready = true;
      smtp = false;
    });
  }
  const storage = "kaboome.mail.availability";
  let hours = $state<Availability>({days:[],from:"",to:""});
  let choosing = $state(false);
  let custom = $state(true);
  function preview() {
    void run(async () => {
      const focus = await api.mailAvailability();
      custom = !focus;
      if (focus) hours = focus;
      else {
        try {
          const saved = JSON.parse(localStorage.getItem(storage) ?? "null");
          if (Array.isArray(saved?.days) && typeof saved.from === "string" && typeof saved.to === "string") hours = saved;
        } catch { /* Device storage may be unavailable. */ }
      }
      chosen = [];
      options = null;
      choosing = true;
    });
  }
  function calculate() {
    void run(async () => {
      const now = new Date();
      const until = new Date(now);
      until.setDate(now.getDate()+7);
      if (custom) {
        try { localStorage.setItem(storage, JSON.stringify(hours)); } catch { /* Optional preference. */ }
      }
      chosen = [];
      options = freeSlots(now, await api.calendar(now,until), hours).map(d => slotText(d,document.documentElement.lang));
    });
  }
  function closeSlots() { if (!busy) { choosing = false; options = null; } }
  mailLayer(() => true, cancel);
  mailLayer(() => choosing, closeSlots);
  mailLayer(() => discard, () => discard = false);
  function insert() {
    text += (text ? "\n\n" : "") + options?.filter(s => chosen.includes(s)).join("\n");
    closeSlots();
  }
  function send() {
    void run(async () => {
      await api.mailSend(source, { ...draft, to: draft.to.trim(), text });
      close(true);
    });
  }
  function cancel() {
    if (busy) return;
    if (text || (!draft.reply && (draft.to || draft.subject))) discard = true;
    else close(false);
  }
</script>

{#snippet footer()}
  <button class="btn text" disabled={busy} onclick={cancel}>{t("common.cancel")}</button>
  <button class="btn primary" disabled={busy || smtp || !ready || !draft.to.trim() || !text.trim()} onclick={send}>{busy ? t("mail.busy") : t("client.send")}</button>
{/snippet}
<Dialog label={title} title={title + " · " + source} width={680} full onClose={cancel} {footer}>
  {#if source === "imap"}
    <button class="btn text" disabled={busy} onclick={() => smtp = !smtp}>{t("client.smtp")}</button>
    {#if smtp}
      <fieldset disabled={busy}>
        <label>{t("mail.server")}<input bind:value={config.host} /></label>
        <label>Port<input type="number" min="1" max="65535" bind:value={config.port} /></label>
        <label><select bind:value={config.starttls} onchange={e => config.port = e.currentTarget.selectedIndex ? 587 : 465}>
          <option value={false}>TLS</option><option value={true}>STARTTLS</option>
        </select></label>
        <label>{t("client.from")}<input type="email" bind:value={config.from} /></label>
        <label>{t("invite.user")}<input bind:value={config.user} /></label>
        <label>{t("invite.password")}<input type="password" autocomplete="new-password" bind:value={config.password} /></label>
        <button class="btn tonal" onclick={save}>{t("common.save")}</button>
      </fieldset>
    {/if}
  {/if}
  <label>{t("client.to")}<input type="email" disabled={busy} bind:value={draft.to} /></label>
  <label>{t("client.subject")}<input disabled={busy} bind:value={draft.subject} /></label>
  <textarea aria-label={t("client.message")} rows="9" disabled={busy} bind:value={text}></textarea>
  <button class="btn tonal" disabled={busy} onclick={preview}>{t("client.slots")}</button>
  {#if error}<p role="alert">{error}</p>{/if}
</Dialog>
{#if choosing}
  <Dialog label={t("client.slots")} title={t("client.slots")} onClose={closeSlots}>
    <p>{t("client.preview")}</p>
    {#if options === null}
      <fieldset disabled={busy || !custom}>
        <div class="days">
          {#each [0,1,2,3,4,5,6] as d}
            <label class="choice"><input type="checkbox" value={d} bind:group={hours.days}/>{weekdayName(d,"short")}</label>
          {/each}
        </div>
        <label>{t("client.begin")}<input type="time" bind:value={hours.from}/></label>
        <label>{t("client.end")}<input type="time" value={hours.to === "24:00" ? "00:00" : hours.to} onchange={e => hours.to = e.currentTarget.value === "00:00" ? "24:00" : e.currentTarget.value}/></label>
      </fieldset>
      <button class="btn primary" disabled={busy || !hours.days.length || !hours.from || hours.to <= hours.from} onclick={calculate}>{t("client.findSlots")}</button>
      {#if error}<p role="alert">{error}</p>{/if}
    {:else}
    {#each options as option}
      <label class="choice"><input type="checkbox" value={option} bind:group={chosen}/>{option}</label>
    {:else}<p>{t("client.noSlot")}</p>{/each}
    <button class="btn text" onclick={() => options=null}>{t("common.back")}</button>
    <button class="btn primary" disabled={!chosen.length} onclick={insert}>{t("client.insert")}</button>
    {/if}
  </Dialog>
{/if}
{#if discard}
  <Dialog label={t("client.discard")} title={t("client.discard")} onClose={() => discard=false}>
    <button class="btn text" onclick={() => discard=false}>{t("common.cancel")}</button>
    <button class="btn primary" onclick={() => close(false)}>{t("client.discard")}</button>
  </Dialog>
{/if}
<style>
  label { display:grid; gap:5px; font-size:14px; margin:10px 0 }
  input,textarea,select { color:inherit; font:inherit; padding:12px; border-radius:14px; background:var(--bg-soft); border:none; min-width:0 }
  textarea { width:100%; box-sizing:border-box; resize:vertical; margin-bottom:10px }
  .days { display:flex; flex-wrap:wrap }
  .choice { display:flex; align-items:center; gap:10px; padding:6px }
  fieldset { border:none; padding:0; min-width:0 }
</style>
