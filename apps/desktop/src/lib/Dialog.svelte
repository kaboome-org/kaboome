<script lang="ts" module>
  /** Open dialogs, the topmost last: only that one reacts to Escape and Tab. */
  const stack: symbol[] = [];
</script>

<script lang="ts">
  // The frame of every dialog: centred on the desktop (or next to `at`), a sheet
  // from below on phones, the whole screen there if `full`.
  import { onMount, type Snippet } from "svelte";
  import { t } from "./i18n/index.svelte";
  import Icon from "./Icon.svelte";

  let {
    label,
    title = "",
    width = 560,
    at = null,
    full = false,
    above = false,
    role = "dialog",
    onClose,
    onBack,
    onSubmit,
    heading,
    actions,
    footer,
    children,
  }: {
    label: string;
    /** Heading; without one the content brings its own. */
    title?: string;
    width?: number;
    /** Next to this point of the window instead of in the middle, without a scrim. */
    at?: { x: number; y: number } | null;
    full?: boolean;
    /** Over other dialogs, e.g. a question about them. */
    above?: boolean;
    role?: "dialog" | "alertdialog";
    onClose: () => void;
    /** An arrow at the start of the heading, for a page inside the dialog. */
    onBack?: () => void;
    /** Ctrl/⌘ + Enter. */
    onSubmit?: () => void;
    /** Instead of a title, e.g. a field for one. */
    heading?: Snippet;
    /** Icon buttons beside the close button. */
    actions?: Snippet;
    footer?: Snippet;
    children: Snippet;
  } = $props();

  const id = Symbol();
  let box: HTMLDivElement;
  let height = $state(0);
  let inner = $state({ w: window.innerWidth, h: window.innerHeight });
  /** Kept inside the window, also when the content grows. */
  const place = $derived(
    at && inner.w > 760
      ? `left: ${Math.max(12, Math.min(at.x, inner.w - Math.min(width, inner.w) - 12))}px; top: ${Math.max(12, Math.min(at.y, inner.h - height - 12))}px;`
      : "",
  );

  onMount(() => {
    stack.push(id);
    const before = document.activeElement as HTMLElement | null;
    // The content may have put the focus somewhere already.
    if (!box.contains(document.activeElement)) box.focus();
    return () => {
      stack.splice(stack.indexOf(id), 1);
      before?.focus?.();
    };
  });

  function onKey(e: KeyboardEvent) {
    // Something inside may have used the key, e.g. to close its suggestions.
    if (e.defaultPrevented || stack.at(-1) !== id) return;
    if (e.key === "Escape") {
      if (onBack) onBack();
      else onClose();
    } else if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) onSubmit?.();
    else if (e.key === "Tab") {
      const all = [...box.querySelectorAll<HTMLElement>("button, input, select, textarea, a[href], [tabindex='0']")].filter((x) => !x.hasAttribute("disabled") && x.offsetParent !== null);
      if (!all.length) return;
      const [first, last] = [all[0], all[all.length - 1]];
      const now = document.activeElement;
      if (e.shiftKey ? now === first || now === box : now === last) {
        e.preventDefault();
        (e.shiftKey ? last : first).focus();
      }
    }
  }
</script>

<svelte:window onkeydown={onKey} onresize={() => (inner = { w: window.innerWidth, h: window.innerHeight })} />

<div class="scrim" class:clear={!!at} class:above role="presentation" onclick={onClose}></div>
<div class="wrap" class:above class:full class:at={!!place} style={place}>
  <div class="dialog" class:full style="--w: {width}px" {role} aria-modal="true" aria-label={label} tabindex="-1" bind:this={box} bind:clientHeight={height}>
    <div class="grip" aria-hidden="true"></div>
    <header>
      {#if onBack}<button class="icon-btn" onclick={onBack} aria-label={t("common.back")}><Icon name="back" /></button>{/if}
      {#if heading}{@render heading()}{:else}{#if title}<h2>{title}</h2>{/if}<span class="space"></span>{/if}
      {@render actions?.()}
      <button class="icon-btn" onclick={onClose} aria-label={t("common.close")}><Icon name="close" /></button>
    </header>
    <div class="body">{@render children()}</div>
    {#if footer}<footer>{@render footer()}</footer>{/if}
  </div>
</div>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 20;
    background: var(--scrim);
  }
  .scrim.clear {
    background: none;
  }
  .wrap {
    position: fixed;
    inset: 0;
    z-index: 21;
    padding: 16px;
    display: grid;
    place-items: center;
    pointer-events: none;
  }
  .above {
    z-index: 40;
  }
  .wrap.at {
    inset: auto;
    padding: 0;
  }
  .dialog {
    pointer-events: auto;
    width: min(var(--w), calc(100vw - 32px));
    max-height: calc(100vh - 32px);
    display: flex;
    flex-direction: column;
    background: var(--surface);
    border-radius: 28px;
    box-shadow: var(--shadow);
    outline: none;
    user-select: text;
    animation: rise 0.18s ease-out;
  }
  .at .dialog {
    border-radius: var(--radius-card);
  }
  @keyframes rise {
    from {
      opacity: 0;
      transform: translateY(8px);
    }
  }
  .grip {
    display: none;
  }
  header {
    flex: none;
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 18px 16px 6px 28px;
  }
  header:has(> .icon-btn:first-child) {
    padding-left: 16px;
  }
  .at header {
    padding: 12px 12px 0 20px;
  }
  h2 {
    margin: 0;
    font-size: 22px;
    font-weight: 600;
    letter-spacing: -0.3px;
    line-height: 1.2;
    overflow-wrap: anywhere;
  }
  .space {
    flex: 1;
  }
  .body {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 6px 28px 22px;
    display: flex;
    flex-direction: column;
    gap: 16px;
    scrollbar-width: thin;
  }
  .at .body {
    padding: 2px 20px 20px;
    gap: 14px;
  }
  footer {
    flex: none;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: flex-end;
    gap: 8px;
    padding: 14px 24px 18px;
    border-top: 1px solid var(--line);
  }
  .at footer {
    border-top: 0;
    padding: 0 20px 20px;
  }
  @media (max-width: 760px) {
    .scrim.clear {
      background: var(--scrim);
    }
    .wrap {
      padding: 0;
      place-items: end stretch;
    }
    .dialog {
      width: 100%;
      max-height: calc(100% - 32px - env(safe-area-inset-top));
      border-radius: 28px 28px 0 0;
      padding-bottom: env(safe-area-inset-bottom);
      min-width: 0;
    }
    .wrap > .dialog {
      max-height: calc(100vh - 32px - env(safe-area-inset-top));
    }
    .grip {
      display: block;
      flex: none;
      width: 36px;
      height: 4px;
      border-radius: 2px;
      background: var(--text-soft);
      opacity: 0.5;
      margin: 10px auto 0;
    }
    header {
      padding: 6px 12px 4px 20px;
    }
    .body {
      padding: 4px 20px 20px;
    }
    footer {
      padding: 12px 20px 16px;
    }
    .wrap > .dialog.full {
      height: 100vh;
      height: 100dvh;
      max-height: none;
      border-radius: 0;
      padding-top: env(safe-area-inset-top);
    }
    .full .grip {
      display: none;
    }
    .full header {
      padding-top: 12px;
    }
  }
</style>
