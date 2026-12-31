<script lang="ts">
  // An answer of the assistant. Elements only, never HTML from the text (no `@html`):
  // it may repeat what other people wrote in an invitation.
  import { t } from "./i18n/index.svelte";
  import { parseMarkdown, type Block, type Inline } from "./markdown";

  let { text, onLink }: { text: string; /** Asks before it opens anything. */ onLink: (url: string) => void } = $props();

  const tree = $derived(parseMarkdown(text));
  const digits = (block: Extract<Block, { t: "list" }>) => String(Math.max(...block.items.map((i) => i.value))).length;
</script>

{#snippet inline(nodes: Inline[])}
  {#each nodes as n, i (i)}{#if n.t === "text"}{n.v}{:else if n.t === "br"}<br />{:else if n.t === "code"}<code>{n.v}</code>{:else if n.t === "strong"}<strong>{@render inline(n.c)}</strong>{:else if n.t === "em"}<em>{@render inline(n.c)}</em>{:else if n.t === "del"}<del>{@render inline(n.c)}</del>{:else}<button type="button" role="link" class="link" title={n.url} onclick={() => onLink(n.url)}>{@render inline(n.c)}</button>{/if}{/each}
{/snippet}

{#snippet blocks(nodes: Block[])}
  {#each nodes as b, i (i)}
    {#if b.t === "p"}
      <p>{@render inline(b.c)}</p>
    {:else if b.t === "h"}
      <!-- Below the headings of the app. -->
      <div class={["h", { big: b.level < 3 }]} role="heading" aria-level={Math.min(b.level + 2, 6)}>{@render inline(b.c)}</div>
    {:else if b.t === "list"}
      <svelte:element this={b.ordered ? "ol" : "ul"} style={b.ordered ? `padding-left: ${digits(b) + 1.5}ch` : undefined}>
        {#each b.items as item, n (n)}
          <li value={b.ordered ? item.value : undefined} class={{ box: item.checked !== null }}>
            {#if item.checked !== null}<span class="check" role="img" aria-label={t(item.checked ? "chat.boxDone" : "chat.boxOpen")}>{item.checked ? "☑" : "☐"}</span>{/if}
            {@render blocks(item.c)}
          </li>
        {/each}
      </svelte:element>
    {:else if b.t === "code"}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <pre tabindex="0"><code>{b.v}</code></pre>
    {:else if b.t === "quote"}
      <blockquote>{@render blocks(b.c)}</blockquote>
    {:else if b.t === "hr"}
      <hr />
    {:else}
      <!-- Scrolls by itself, so the keyboard has to reach it. -->
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div class="table" tabindex="0" role="region" aria-label={t("chat.table")}>
        <table>
          <thead><tr>{#each b.head as c, n (n)}<th scope="col" style:text-align={b.align[n]}>{@render inline(c)}</th>{/each}</tr></thead>
          <tbody>
            {#each b.rows as row, r (r)}<tr>{#each row as c, n (n)}<td style:text-align={b.align[n]}>{@render inline(c)}</td>{/each}</tr>{/each}
          </tbody>
        </table>
      </div>
    {/if}
  {/each}
{/snippet}

<div class="md">{@render blocks(tree)}</div>

<style>
  .md :global(> :first-child),
  li :global(> :first-child),
  blockquote :global(> :first-child) {
    margin-top: 0;
  }
  .md :global(> :last-child),
  li :global(> :last-child),
  blockquote :global(> :last-child) {
    margin-bottom: 0;
  }
  p {
    margin: 0 0 6px;
  }
  .h {
    margin: 12px 0 4px;
    font-weight: 600;
  }
  .big {
    font-size: 16px;
  }
  ul,
  ol {
    margin: 4px 0 6px;
    padding-left: 18px;
  }
  li {
    margin: 2px 0;
  }
  .box {
    list-style: none;
    position: relative;
  }
  .check {
    position: absolute;
    left: -18px;
  }
  /* The box is not the item's first text. */
  .check + :global(*) {
    margin-top: 0;
  }
  code {
    font: 0.92em/1.45 ui-monospace, "SF Mono", Menlo, monospace;
    background: var(--surface);
    border-radius: 5px;
    padding: 1px 4px;
  }
  pre {
    margin: 6px 0;
    padding: 10px 12px;
    border-radius: 12px;
    background: var(--surface);
    overflow-x: auto;
    overflow-wrap: normal;
    white-space: pre;
  }
  pre code {
    background: none;
    padding: 0;
  }
  blockquote {
    margin: 6px 0;
    padding-left: 12px;
    border-left: 3px solid var(--line);
    color: var(--text-soft);
  }
  hr {
    margin: 10px 0;
    border: 0;
    border-top: 1px solid var(--line);
  }
  .table {
    margin: 6px 0;
    max-width: 100%;
    overflow-x: auto;
    border-radius: 12px;
    background: var(--surface);
  }
  table {
    border-collapse: collapse;
    font-size: 13.5px;
  }
  th,
  td {
    padding: 7px 12px;
    text-align: left;
    vertical-align: top;
    /* Words stay whole, so a wide table scrolls instead of breaking every letter. */
    overflow-wrap: normal;
    min-width: 4em;
    max-width: 260px;
  }
  th {
    font-weight: 600;
    white-space: nowrap;
  }
  tbody tr {
    border-top: 1px solid var(--line);
  }
  .link {
    display: inline;
    border: 0;
    background: none;
    padding: 0;
    font: inherit;
    text-align: left;
    color: var(--accent);
    text-decoration: underline;
    overflow-wrap: anywhere;
    user-select: text;
    cursor: pointer;
  }
</style>
