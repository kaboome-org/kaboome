<script lang="ts">
  // Quarter hours to pick from, and a field for any other minute.
  import { onMount } from "svelte";
  import { fmtMinutes } from "./dates";
  import { t } from "./i18n/index.svelte";
  import { timeChoices } from "./when";

  let {
    value,
    after = null,
    onPick,
  }: {
    /** `HH:MM` */
    value: string;
    /** For an end: only what follows this time, with the length. */
    after?: string | null;
    /** `stay`: typed in the exact field; the panel remains, as more may follow. */
    onPick: (time: string, stay?: boolean) => void;
  } = $props();

  /** The exact field holds a complete time after every key: it only counts once
   *  the field is left or Enter is pressed. */
  let typed = $state("");
  $effect(() => {
    typed = value;
  });
  function commit(stay: boolean) {
    if (typed && typed !== value) onPick(typed, stay);
    else if (!stay) onPick(value);
  }

  const choices = $derived(timeChoices(after));
  let box: HTMLDivElement;
  onMount(() => {
    const on = box.querySelector<HTMLElement>(".on") ?? box.querySelector<HTMLElement>(`[data-time="${after ? "" : value.slice(0, 2) + ":00"}"]`);
    if (on) box.scrollTop = on.offsetTop - box.offsetTop - 50;
  });
</script>

<div class="panel" role="group" aria-label={t("when.pickTime")}>
  <label>{t("when.exact")} <input
      type="time"
      bind:value={typed}
      onkeydown={(e) => {
        if (e.key !== "Enter" || e.metaKey || e.ctrlKey) return;
        // Not the form around it.
        e.preventDefault();
        commit(false);
      }}
      onblur={(e) => {
        // On the way to one of the quarter hours: that one is meant.
        if (!(e.relatedTarget instanceof Node && box.contains(e.relatedTarget))) commit(true);
      }}
    /></label>
  <div class="times" bind:this={box}>
    {#each choices as c (c.time)}
      <button type="button" class:on={c.time === value} aria-pressed={c.time === value} data-time={c.time} onclick={() => onPick(c.time)}>
        {c.time}{#if c.length !== null}<small>{fmtMinutes(c.length)}</small>{/if}
      </button>
    {/each}
  </div>
</div>

<style>
  .panel {
    border: 1px solid var(--line);
    border-radius: 18px;
    padding: 8px;
  }
  label {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 0 4px 8px 10px;
    color: var(--text-soft);
  }
  .times {
    height: 164px;
    overflow-y: auto;
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 4px;
    align-content: start;
    scrollbar-width: thin;
  }
  button {
    min-height: 40px;
    border: 0;
    border-radius: 12px;
    background: none;
    padding: 0;
    font-weight: 500;
    font-variant-numeric: tabular-nums;
    line-height: 1.2;
  }
  button:hover {
    background: var(--bg-hover);
  }
  small {
    display: block;
    font-size: 11px;
    font-weight: 400;
    opacity: 0.8;
  }
  .on,
  .on:hover {
    background: var(--accent);
    color: var(--on-accent);
    font-weight: 600;
  }
</style>
