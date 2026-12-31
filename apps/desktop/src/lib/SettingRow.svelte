<script lang="ts">
  // One setting: what it is, a line about it, and its control.
  import type { Snippet } from "svelte";

  let { title, hint = "", stacked = false, children }: { title: string; hint?: string; /** On phones the control goes below. */ stacked?: boolean; children: Snippet } = $props();
</script>

<div class={["row", { stacked }]}>
  <span class="text"><strong>{title}</strong>{#if hint}<small>{hint}</small>{/if}</span>
  <span class="control">{@render children()}</span>
</div>

<style>
  .row {
    display: flex;
    align-items: center;
    gap: 16px;
    min-height: 72px;
    padding: 12px 0;
    border-bottom: 1px solid var(--line);
  }
  .text {
    flex: 1;
    min-width: 0;
  }
  strong {
    display: block;
    font-weight: 600;
    font-size: 15px;
  }
  small {
    display: block;
    margin-top: 2px;
    font-size: 13px;
    line-height: 1.45;
    color: var(--text-soft);
  }
  .control {
    flex: none;
    max-width: 60%;
  }
  @media (max-width: 760px) {
    .stacked {
      flex-direction: column;
      align-items: stretch;
      gap: 10px;
    }
    .stacked .control {
      max-width: none;
    }
  }
</style>
