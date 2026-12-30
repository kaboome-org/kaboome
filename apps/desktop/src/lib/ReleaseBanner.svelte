<!-- Events that should show details in a calendar the user has not confirmed them for: a
     banner, and a dialog that lists them and who would read what. -->
<script lang="ts">
  import { accountWithProvider } from "./accounts.svelte";
  import { api, type Unconfirmed } from "./api";
  import { fmtDayMonth, fmtTime } from "./dates";
  import Dialog from "./Dialog.svelte";
  import { t, tn } from "./i18n/index.svelte";

  let { events, onDone }: { events: Unconfirmed[]; onDone: () => Promise<void> } = $props();

  let open = $state(false);
  let left = $state<string[]>([]);
  let busy = $state(false);
  let error = $state("");
  const chosen = $derived(events.filter((e) => !left.includes(e.uid)));

  function when(e: Unconfirmed): string {
    const d = new Date(e.start);
    return e.all_day ? fmtDayMonth(d) : `${fmtDayMonth(d)}, ${fmtTime(d)}`;
  }

  function pick(uid: string, on: boolean) {
    left = on ? left.filter((x) => x !== uid) : [...left, uid];
  }

  async function answer(show: boolean) {
    if (!chosen.length) return;
    busy = true;
    error = "";
    try {
      await api.answerUnconfirmed(chosen, show);
      await onDone();
      if (!events.length) open = false;
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }
</script>

{#if events.length}
  <section class="release" aria-label={tn("release.title", events.length)}>
    <strong role="status">{tn("release.title", events.length)}</strong>
    <button class="btn primary" onclick={() => ([open, left, error] = [true, [], ""])}>{t("release.look")}</button>
  </section>
{/if}

{#if open && events.length}
  {#snippet footer()}
    <button class="btn" onclick={() => answer(false)} disabled={busy || !chosen.length}>{t("release.keep")}</button>
    <button class="btn primary danger" onclick={() => answer(true)} disabled={busy || !chosen.length}>{t("release.show")}</button>
  {/snippet}
  <Dialog label={tn("release.title", events.length)} title={tn("release.title", events.length)} width={560} onClose={() => (open = false)} {footer}>
    <p>{t("release.why")}</p>
    <ul>
      {#each events as e (e.uid)}
        <li>
          <label>
            <input type="checkbox" checked={!left.includes(e.uid)} onchange={(ev) => pick(e.uid, ev.currentTarget.checked)} />
            <span>
              <strong>{e.title}</strong>
              <small>{when(e)} · {e.accounts.map(accountWithProvider).join(", ")}</small>
            </span>
          </label>
        </li>
      {/each}
    </ul>
    <p>{t("release.warn")}</p>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  </Dialog>
{/if}

<style>
  .release {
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
  .release strong {
    flex: 1 1 auto;
    font-weight: 600;
  }
  p {
    margin: 0 0 10px;
    color: var(--text-soft);
  }
  ul {
    list-style: none;
    margin: 0 0 10px;
    padding: 0;
    max-height: 40vh;
    overflow-y: auto;
  }
  label {
    display: flex;
    align-items: center;
    gap: 12px;
    min-height: 44px;
  }
  label span {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  small {
    display: block;
    color: var(--text-soft);
  }
  .error {
    color: var(--danger);
  }
</style>
