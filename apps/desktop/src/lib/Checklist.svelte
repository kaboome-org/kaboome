<script lang="ts">
  // The checklist in a task's notes: check boxes, counters (a pie that fills
  // up, +1 per click, right-click −1) and time lines (worked vs. what is left).
  // The notes stay a template; every click is recorded for the current
  // occurrence (see kaboome-core/src/checklist.rs).
  import { api, type Checklist, type ChecklistLine } from "./api";
  import { cheer } from "./Cheer.svelte";
  import { parseAmount } from "./counter";
  import { fmtMinutes } from "./dates";
  import { t } from "./i18n/index.svelte";

  let {
    checklist,
    compact = false,
    readonly = false,
    onStep,
    onLeft,
    onError,
  }: {
    checklist: Checklist;
    /** In the task list: smaller, without reminder chips. */
    compact?: boolean;
    /** Shown only (events from Google or Outlook). */
    readonly?: boolean;
    /** Check off (+1) or back (−1), a counter by any amount; resolves once the state is saved and reloaded. */
    onStep: (key: string, delta: number) => Promise<void>;
    /** "About this much left" on a time line, in minutes. */
    onLeft: (key: string, minutes: number) => Promise<void>;
    onError: (message: string) => void;
  } = $props();

  let editingKey = $state<string | null>(null);
  let leftInput = $state("");

  /** Share done, 0–1. */
  function share(l: ChecklistLine): number {
    if (l.kind === "count") return Math.min(1, l.count / Math.max(1, l.target));
    if (l.kind === "time") return l.done ? 1 : l.worked_min / Math.max(1, l.worked_min + l.remaining_min);
    return l.done ? 1 : 0;
  }

  /** Pie slice as an SVG path (radius 8 around 9,9). */
  function slice(f: number): string {
    if (f <= 0) return "";
    if (f >= 1) return "M9 1 A8 8 0 1 1 8.99 1 Z";
    const a = f * 2 * Math.PI;
    const x = 9 + 8 * Math.sin(a);
    const y = 9 - 8 * Math.cos(a);
    return `M9 9 L9 1 A8 8 0 ${f > 0.5 ? 1 : 0} 1 ${x.toFixed(2)} ${y.toFixed(2)} Z`;
  }

  async function step(l: ChecklistLine, delta: number, el: HTMLElement) {
    try {
      const anchor = el.getBoundingClientRect();
      await onStep(l.key, delta);
      if (delta > 0) {
        const completes = l.kind === "count" ? l.count < l.target && l.count + delta >= l.target : true;
        cheer(completes ? "done" : "start", anchor);
      }
    } catch (e) {
      onError(String(e));
    }
  }

  function editLeft(l: ChecklistLine) {
    editingKey = l.key;
    leftInput = l.remaining_min >= 60 ? String(Math.round((l.remaining_min / 60) * 10) / 10) : `${l.remaining_min}m`;
  }

  let amountInput = $state("");
  function editAmount(l: ChecklistLine) {
    editingKey = l.key;
    amountInput = "";
  }

  async function saveAmount(l: ChecklistLine, el: HTMLElement) {
    const n = parseAmount(amountInput);
    if (n === null) {
      onError(t("checklist.amountInvalid"));
      return;
    }
    editingKey = null;
    await step(l, n, el);
  }

  /** Focuses an input as it appears, with its text selected for overtyping. */
  function focusSelect(el: HTMLInputElement) {
    el.focus();
    el.select();
  }

  /** "2", "1.5", "2h", "90m", "1h30m" → minutes */
  function parseLeft(s: string): number | null {
    const v = s.trim().toLowerCase().replace(",", ".");
    if (/^\d+(\.\d+)?h?$/.test(v)) return Math.round(parseFloat(v) * 60);
    const m = /^(?:(\d+)h)?\s*(?:(\d+)m(?:in)?)?$/.exec(v);
    if (m && (m[1] || m[2])) return (Number(m[1] ?? 0) * 60) + Number(m[2] ?? 0);
    return null;
  }

  async function saveLeft(l: ChecklistLine, el: HTMLElement) {
    const minutes = parseLeft(leftInput);
    if (minutes === null) {
      onError(t("checklist.leftInvalid"));
      return;
    }
    editingKey = null;
    try {
      const anchor = el.getBoundingClientRect();
      await onLeft(l.key, minutes);
      if (minutes < l.remaining_min) cheer(minutes === 0 ? "done" : "start", anchor);
    } catch (e) {
      onError(String(e));
    }
  }

  /** The label with Markdown links `[text](url)` as clickable parts. */
  function parts(label: string): { text: string; url?: string }[] {
    const out: { text: string; url?: string }[] = [];
    const re = /\[([^\]]+)\]\(([^)\s]+)\)/g;
    let last = 0;
    for (const m of label.matchAll(re)) {
      if (m.index! > last) out.push({ text: label.slice(last, m.index) });
      out.push({ text: m[1], url: m[2] });
      last = m.index! + m[0].length;
    }
    if (last < label.length) out.push({ text: label.slice(last) });
    return out;
  }

  async function open(url: string) {
    try {
      await api.openUrl(url);
    } catch (e) {
      onError(String(e));
    }
  }
</script>

{#if checklist.error}
  <p class="error" role="alert">{checklist.error}</p>
{:else if checklist.lines.length}
  <ul class={["checklist", { compact }]}>
    {#each checklist.lines as l (l.key)}
      <li class={{ done: l.done }} style="--indent: {Math.min(l.indent, 8) * 6}px">
        {#if l.kind === "check"}
          <input
            type="checkbox"
            disabled={readonly}
            checked={l.done}
            onchange={(e) => step(l, l.done ? -1 : 1, e.currentTarget as HTMLElement)}
            aria-label={t(l.done ? "checklist.uncheck" : "checklist.check", { line: l.label })}
          />
        {:else}
          <button
            class="pie"
            disabled={readonly}
            onclick={(e) => (l.kind === "count" ? step(l, 1, e.currentTarget as HTMLElement) : l.done ? step(l, -1, e.currentTarget as HTMLElement) : step(l, 1, e.currentTarget as HTMLElement))}
            oncontextmenu={(e) => {
              e.preventDefault();
              if (l.kind === "count" && l.count > 0) step(l, -1, e.currentTarget as HTMLElement);
            }}
            title={l.kind === "count" ? t("checklist.countHint") : t(l.done ? "checklist.uncheck" : "checklist.check", { line: l.label })}
            aria-label={l.kind === "count"
              ? t("checklist.countLabel", { line: l.label, count: l.count, target: l.target })
              : t("checklist.timeLabel", { line: l.label, worked: fmtMinutes(l.worked_min), left: fmtMinutes(l.remaining_min) })}
          >
            <svg viewBox="0 0 18 18" width="18" height="18" aria-hidden="true">
              <circle cx="9" cy="9" r="8" class="ring" />
              <path d={slice(share(l))} class="fill" />
            </svg>
          </button>
        {/if}
        <span class="label">
          {#each parts(l.label) as p, i (i)}
            {#if p.url}<a href={p.url} onclick={(e) => { e.preventDefault(); open(p.url!); }}>{p.text}</a>{:else}{p.text}{/if}
          {/each}
        </span>
        {#if l.kind === "count"}
          {#if readonly}
            <span class="num">{l.count}/{l.target}</span>
          {:else if editingKey === l.key}
            <form class="left" onsubmit={(e) => { e.preventDefault(); void saveAmount(l, e.currentTarget as HTMLElement); }}>
              <label>{t("checklist.amount")} <input bind:value={amountInput} size="5" inputmode="text" placeholder="10" {@attach focusSelect} onkeydown={(e) => { if (e.key === "Escape") { e.stopPropagation(); editingKey = null; } }} aria-label={t("checklist.amountLabel", { line: l.label })} /></label>
              <button class="link" type="submit">{t("checklist.amountAdd")}</button>
            </form>
          {:else}
            <button class="num link" onclick={() => editAmount(l)} title={t("checklist.amountHint")} aria-label={t("checklist.amountLabel", { line: l.label })}>{l.count}/{l.target}</button>
          {/if}
        {:else if l.kind === "time"}
          {#if readonly}
            <span class="num">{l.done ? fmtMinutes(l.worked_min) : t("checklist.leftShort", { time: fmtMinutes(l.remaining_min) })}</span>
          {:else if editingKey === l.key}
            <form class="left" onsubmit={(e) => { e.preventDefault(); saveLeft(l, e.currentTarget as HTMLElement); }}>
              <label>{t("checklist.left")} <input bind:value={leftInput} size="5" {@attach focusSelect} aria-label={t("checklist.leftLabel", { line: l.label })} /></label>
              <button class="link" type="submit">{t("common.save")}</button>
            </form>
          {:else}
            <button class="num link" onclick={() => editLeft(l)} title={t("checklist.leftHint")}>
              {l.done ? fmtMinutes(l.worked_min) : t("checklist.leftShort", { time: fmtMinutes(l.remaining_min) })}
            </button>
          {/if}
        {/if}
        {#if !compact}
          {#each l.reminders as r, i (i)}<span class="chip">{r}</span>{/each}
        {/if}
      </li>
    {/each}
  </ul>
{/if}

<style>
  .checklist {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .checklist li {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    padding-left: var(--indent);
    font-size: 14px;
  }
  .compact {
    gap: 2px;
  }
  .compact li {
    font-size: 12px;
    gap: 6px;
  }
  .done .label {
    color: var(--text-soft);
    text-decoration: line-through;
  }
  .label {
    flex: 1;
    min-width: 0;
  }
  .label a {
    color: var(--accent);
  }
  .pie {
    border: 0;
    background: none;
    padding: 0;
    line-height: 0;
    cursor: pointer;
  }
  .ring {
    fill: none;
    stroke: var(--line);
    stroke-width: 1.5;
  }
  .fill {
    fill: var(--accent);
  }
  .done .fill {
    fill: var(--ok, var(--accent));
  }
  .num {
    color: var(--text-soft);
    font-size: 12px;
    font-variant-numeric: tabular-nums;
  }
  .link {
    border: 0;
    background: none;
    padding: 0;
    cursor: pointer;
  }
  form.left {
    display: inline-flex;
    gap: 6px;
    align-items: center;
    font-size: 12px;
  }
  form.left input {
    width: 56px;
  }
  .chip {
    font-size: 11px;
    color: var(--text-soft);
    background: var(--accent-soft);
    border-radius: 10px;
    padding: 1px 8px;
    white-space: nowrap;
  }
  .error {
    background: var(--danger-soft);
    color: var(--danger);
    border-radius: var(--radius);
    padding: 6px 10px;
    margin: 0;
    font-size: 12px;
  }
</style>
