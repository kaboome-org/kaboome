<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { t } from "./i18n/index.svelte";

  let { refresh }: { refresh: () => Promise<void> } = $props();
  type Draft = { title: string; link: string; details: string };
  let links = $state<Draft[]>([]);
  let start = $state("");
  let end = $state("");
  let message = $state("");
  let busy = $state(false);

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

  async function schedule(draft: Draft) {
    busy = true;
    try {
      const staged = await invoke<boolean>("schedule_invitation", {
        draft, start: new Date(start).toISOString(), end: new Date(end).toISOString(),
      });
      message = staged ? "" : t("invite.none");
      links = links.filter((d) => d !== draft);
      start = end = "";
      await refresh();
    } catch (e) {
      message = String(e);
    } finally {
      busy = false;
    }
  }
</script>

<details>
  <summary>{t("invite.title")}</summary>
  <p>{t("invite.hint")}</p>
  <input type="file" accept=".ics,.eml,text/calendar,message/rfc822" disabled={busy}
    onchange={(e) => { void load(e.currentTarget.files?.[0]); e.currentTarget.value = ""; }} />
  {#each links as draft}
    <p>{draft.title} · {draft.link}</p>
    <label>{t("invite.start")} <input type="datetime-local" bind:value={start} /></label>
    <label>{t("invite.end")} <input type="datetime-local" bind:value={end} /></label>
    <button class="btn" disabled={busy || !start || end <= start} onclick={() => schedule(draft)}>{t("invite.stage")}</button>
  {/each}
  <p role="status">{message}</p>
</details>

<style>
  summary { cursor: pointer; color: var(--accent); }
  p { overflow-wrap: anywhere; font-size: 13px; }
  label { display: block; margin: 6px 0; }
  input { max-width: 100%; }
</style>
