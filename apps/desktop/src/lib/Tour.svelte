<script lang="ts" module>
  const KEY = "kaboome.tourSeen";
  export function tourSeen(): boolean {
    try {
      return localStorage.getItem(KEY) === "1";
    } catch {
      // Without storage it would come back at every start.
      return true;
    }
  }
</script>

<script lang="ts">
  // Three hints after the setup, next to what they are about.
  import { onMount } from "svelte";
  import { t } from "./i18n/index.svelte";

  let { narrow, onClose }: { narrow: boolean; onClose: () => void } = $props();
  const STEPS = ["create", "calendar", "tasks"] as const;
  let step = $state(0);
  let next: HTMLButtonElement;
  const id = $derived(STEPS[step]);

  function done() {
    try {
      localStorage.setItem(KEY, "1");
    } catch {
      /* it shows again next time */
    }
    onClose();
  }
  onMount(() => next.focus());
</script>

<svelte:window onkeydown={(e) => e.key === "Escape" && done()} />

<div class={[`card ${id}`, { narrow }]} role="dialog" aria-label={t("tour.title")} aria-live="polite">
  <small>{t("tour.step", { n: step + 1, of: STEPS.length })}</small>
  <h2>{t(`tour.${id}`)}</h2>
  <p>{t(narrow && id !== "calendar" ? `tour.${id}Phone` : `tour.${id}Text`)}</p>
  <div>
    <button class="skip" onclick={done}>{t("tour.skip")}</button>
    <button class="next" bind:this={next} onclick={() => (step < STEPS.length - 1 ? step++ : done())}>{t(step < STEPS.length - 1 ? "tour.next" : "tour.go")}</button>
  </div>
</div>

<style>
  .card {
    position: fixed;
    z-index: 25;
    width: 340px;
    max-width: calc(100vw - 24px);
    padding: 22px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    background: var(--accent);
    color: var(--on-accent);
    border-radius: var(--radius-card);
    box-shadow: var(--shadow);
  }
  .create {
    left: 200px;
    top: 76px;
  }
  .calendar {
    left: 36%;
    top: 330px;
  }
  .tasks {
    right: 364px;
    top: 180px;
  }
  .narrow {
    left: 12px;
    right: 12px;
    top: auto;
    width: auto;
    bottom: calc(170px + env(safe-area-inset-bottom));
  }
  small {
    font-size: 13px;
    font-weight: 600;
  }
  h2 {
    margin: 0;
    font-size: 20px;
    font-weight: 600;
  }
  p {
    margin: 0;
    font-size: 15px;
    line-height: 1.5;
  }
  div div {
    display: flex;
    justify-content: flex-end;
    gap: 4px;
    margin-top: 6px;
  }
  button {
    min-height: 44px;
    border: 0;
    border-radius: 22px;
    background: none;
    padding: 0 16px;
  }
  .next {
    background: var(--on-accent);
    color: var(--accent);
    font-weight: 600;
    padding: 0 22px;
  }
  button:focus-visible {
    outline-color: var(--on-accent);
  }
</style>
