<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { t } from "./i18n/index.svelte";

  let recent = $state(false);
  let { mobile = false, refresh }: { mobile?: boolean; refresh: () => Promise<void> } = $props();
  type Draft = { title: string; link: string; details: string };
  type Source = "imap" | "gmail" | "outlook";
  type Inbox = { source: Source; drafts: Draft[] };
  let inboxes = $state<Inbox[]>([]);
  let host = $state("");
  let port = $state(993);
  let user = $state("");
  let password = $state("");
  let links = $state<Draft[]>([]);
  let times = $state<Record<string, { start?: string; end?: string }>>({});
  let message = $state("");
  let busy = $state(false);

  onMount(() => { if (mobile) void update(); });

  async function update(action?: () => Promise<unknown>) {
    busy = true;
    message = "";
    try {
      await action?.();
      inboxes = await invoke<Inbox[]>("mail_status");
      if (mobile) recent = await invoke<boolean>("recent_mail");
    } catch (e) {
      message = String(e);
    } finally {
      busy = false;
      password = "";
    }
  }

  function remove(source: Source, link: string | null) {
    return update(() => invoke("mail_remove", { source, link }));
  }

  async function load(file?: File) {
    if (!file) return;
    busy = true;
    try {
      if (file.size > 2 * 1024 * 1024) throw Error(t("invite.size"));
      const raw = Array.from(new Uint8Array(await file.arrayBuffer()));
      const result = await invoke<{ staged: number; links: Draft[] }>("import_invitation", { raw });
      links = result.links;
      message = result.staged || links.length ? "" : t("invite.none");
    } catch (e) {
      message = String(e);
    } finally {
      busy = false;
      await refresh();
    }
  }

  async function schedule(draft: Draft, start: string, end: string, source?: Source) {
    busy = true;
    try {
      const staged = await invoke<boolean>("schedule_invitation", {
        draft, start: new Date(start).toISOString(), end: new Date(end).toISOString(),
      });
      if (source) await remove(source, draft.link);
      message = staged ? "" : t("invite.none");
      links = links.filter((d) => d !== draft);
      delete times[draft.link];
      await refresh();
    } catch (e) {
      message = String(e);
    } finally {
      busy = false;
    }
  }
</script>

<details open={mobile} ontoggle={(e) => { if (e.currentTarget.open && !busy) void update(); }}>
  <summary>{t("invite.title")}</summary>
  <p>{t("invite.hint")}</p>
  <input type="file" accept=".ics,.eml,text/calendar,message/rfc822" disabled={busy}
    onchange={(e) => { void load(e.currentTarget.files?.[0]); e.currentTarget.value = ""; }} />
  <p>{t("invite.mail")}</p>
  {#if mobile}
    <label><input type="checkbox" checked={recent} disabled={busy}
      onchange={(e) => { const enabled = e.currentTarget.checked; void update(() => invoke("recent_mail", { enabled })); }} />
      {t("invite.recent")}
    </label>
  {/if}
  {#if !inboxes.some((i) => i.source === "imap")}
    <details>
      <summary>IMAP · TLS</summary>
      <label>Server <input bind:value={host} placeholder="imap.example.org" /></label>
      <label>Port <input type="number" min="1" max="65535" bind:value={port} /></label>
      <label>{t("invite.user")} <input bind:value={user} autocomplete="username" /></label>
      <label>{t("invite.password")} <input type="password" bind:value={password} autocomplete="current-password" /></label>
      <button class="btn" disabled={busy || !host || !user || !password || !port}
        onclick={() => update(() => invoke("imap_connect", { host, port, user, password }))}>{t("invite.connect")}</button>
    </details>
  {/if}
  {#if !inboxes.some((i) => i.source === "gmail")}
    <button class="btn" disabled={busy} onclick={() => update(() => invoke("mail_authorize", { source: "gmail" }))}>Gmail · {t("invite.connect")}</button>
  {/if}
  {#if !inboxes.some((i) => i.source === "outlook")}
    <button class="btn" disabled={busy} onclick={() => update(() => invoke("mail_authorize", { source: "outlook" }))}>Outlook · {t("invite.connect")}</button>
  {/if}
  {#each inboxes as inbox}
    <p>{inbox.source.toUpperCase()} <button class="btn" disabled={busy} onclick={() => remove(inbox.source, null)}>{t("invite.disconnect")}</button></p>
  {/each}
  {#each [...links.map(draft => ({ draft, source: undefined })), ...inboxes.flatMap(i => i.drafts.map(draft => ({ draft, source: i.source })))] as { draft, source }}
    {@const start = times[draft.link]?.start ?? ""}
    {@const end = times[draft.link]?.end ?? ""}
    <p>{draft.title} · {draft.link}</p>
    <label>{t("invite.start")} <input type="datetime-local" value={start} oninput={(e) => times[draft.link] = { start: e.currentTarget.value, end }} /></label>
    <label>{t("invite.end")} <input type="datetime-local" value={end} oninput={(e) => times[draft.link] = { start, end: e.currentTarget.value }} /></label>
    <button class="btn" disabled={busy || !start || end <= start} onclick={() => schedule(draft, start, end, source)}>{t("invite.stage")}</button>
    {#if source}<button class="btn" disabled={busy} onclick={() => remove(source, draft.link)}>{t("common.remove")}</button>{/if}
  {/each}
  <p role="status">{message}</p>
</details>

<style>
  summary { cursor: pointer; color: var(--accent); }
  p { overflow-wrap: anywhere; font-size: 13px; }
  label { display: block; margin: 6px 0; }
  input { max-width: 100%; }
</style>
