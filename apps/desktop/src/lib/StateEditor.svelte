<script lang="ts">
  // A state (sick, away, kids at home …) with everything it changes.
  import { onMount, untrack } from "svelte";
  import type { StateDto, TaskDto } from "./api";
  import { fromLocalInput, toLocalInput } from "./dates";
  import Dialog from "./Dialog.svelte";
  import { t } from "./i18n/index.svelte";
  import MomentField from "./MomentField.svelte";
  import { matchSuggestion, suggestions } from "./rrule";

  let {
    item,
    routines,
    onSave,
    onDelete,
    onClose,
  }: {
    item: StateDto;
    /** Recurring tasks, to pause while the state lasts. */
    routines: TaskDto[];
    onSave: (item: StateDto) => Promise<void>;
    onDelete: (item: StateDto) => void;
    onClose: () => void;
  } = $props();

  const initial = untrack(() => item);
  /** A stored rule as the suggestion it matches (same text as the choice), else as it is. */
  function suggestedRule(rrule: string | null | undefined, start: Date): string {
    if (!rrule) return "";
    const id = matchSuggestion(rrule, start);
    return suggestions(start).find((o) => o.id === id)?.rrule ?? rrule;
  }
  function minutesOf(rule: string | undefined): string {
    const m = rule ? /PT(?:(\d+)H)?(?:(\d+)M)?/.exec(rule) : null;
    return m ? String(Number(m[1] ?? 0) * 60 + Number(m[2] ?? 0)) : "";
  }

  let title = $state(initial.title);
  let notes = $state(initial.notes);
  let from = $state(toLocalInput(initial.start));
  let until = $state(toLocalInput(initial.end));
  let repeat = $state(suggestedRule(initial.repeat, new Date(initial.start)));
  let noFocus = $state(initial.rules.includes("nofocus"));
  let focusMax = $state(minutesOf(initial.rules.find((r) => r.startsWith("focusmax="))));
  let paused = $state(initial.rules.filter((r) => r.startsWith("pause=")).map((r) => r.slice(6)));
  let busy = $state(false);
  let error = $state("");
  let input: HTMLInputElement;
  onMount(() => input.focus());

  /** Repetition choices; a rule they do not cover stays as it is. */
  const repeats = $derived.by(() => {
    const opts = suggestions(new Date(fromLocalInput(from) ?? initial.start)).map((o) => ({ rrule: o.rrule, label: o.label }));
    const cur = initial.repeat;
    if (cur && !opts.some((o) => o.rrule === cur)) opts.push({ rrule: cur, label: t("state.repeatOther") });
    return opts;
  });

  async function save() {
    if (!title.trim()) return;
    if (repeat && !until) {
      error = t("state.needsEnd");
      return;
    }
    // Rules the form does not show (learned by the assistant) stay as they are.
    const kept = initial.rules.filter((r) => !r.startsWith("pause=") && r !== "nofocus" && !r.startsWith("focusmax="));
    const max = Math.round(Number(focusMax));
    busy = true;
    error = "";
    try {
      await onSave({
        ...initial,
        title,
        notes,
        start: fromLocalInput(from) ?? initial.start,
        end: fromLocalInput(until),
        repeat: repeat || null,
        rules: [...kept, ...paused.map((uid) => `pause=${uid}`), ...(noFocus ? ["nofocus"] : []), ...(max > 0 ? [`focusmax=PT${max}M`] : [])],
      });
      onClose();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }
</script>

{#snippet footer()}
  {#if initial.uid}<button class="btn text danger" onclick={() => onDelete(initial)} disabled={busy}>{t("common.delete")}</button>{/if}
  <span class="spacer"></span>
  <button class="btn text" onclick={onClose}>{t("common.cancel")}</button>
  <button class="btn primary" onclick={save} disabled={busy || !title.trim()}>{t("common.save")}</button>
{/snippet}

<Dialog label={t("state.title")} title={t("state.title")} width={560} {onClose} onSubmit={save} {footer}>
  <input class="headline" placeholder={t("state.namePlaceholder")} aria-label={t("state.name")} bind:value={title} bind:this={input} />
  <section><h3>{t("state.from")}</h3><MomentField value={from} label={t("state.from")} time="00:00" onChange={(v) => (from = v)} /></section>
  <section><h3>{t("event.end")}</h3><MomentField value={until} label={t("event.end")} empty={t("side.untilFurther")} time="00:00" min={from.slice(0, 10)} onChange={(v) => (until = v)} /></section>
  <label class="stack"><span>{t("event.repeat")}</span>
    <select bind:value={repeat}>
      <option value="">{t("rrule.none")}</option>
      {#each repeats as o (o.rrule)}<option value={o.rrule}>{o.label}</option>{/each}
    </select>
  </label>
  <label class="between"><span>{t("state.noFocus")}</span><input type="checkbox" class="switch" bind:checked={noFocus} /></label>
  <label class="between"><span>{t("state.focusMax")}</span><input type="number" min="0" step="15" bind:value={focusMax} /></label>
  {#if routines.length}
    <section>
      <h3>{t("state.pause")}</h3>
      {#each routines as r (r.uid)}<label class="check"><input type="checkbox" value={r.uid} bind:group={paused} /> {r.title}</label>{/each}
    </section>
  {/if}
  <textarea rows="2" placeholder={t("state.notes")} aria-label={t("state.notes")} bind:value={notes}></textarea>
  {#if error}<div class="error" role="alert">{error}</div>{/if}
</Dialog>

<style>
  section,
  .stack {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  h3,
  .stack span {
    margin: 0;
    font-size: 13px;
    font-weight: 600;
    color: var(--text-soft);
  }
  .between {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    font-weight: 600;
  }
  .between input[type="number"] {
    width: 84px;
  }
  .check {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  textarea {
    resize: vertical;
    padding: 12px 14px;
  }
  .error {
    background: var(--danger-soft);
    color: var(--danger);
    border-radius: var(--radius);
    padding: 10px 14px;
  }
  .spacer {
    flex: 1;
  }
</style>
