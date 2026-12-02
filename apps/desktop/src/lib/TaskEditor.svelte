<script lang="ts">
  import { t as tr } from "./i18n/index.svelte";
  import type { Key } from "./i18n/en";
  import { onMount, untrack } from "svelte";
  import type { TaskDto } from "./api";
  import { accountLabel, accountStyle, accounts } from "./accounts.svelte";
  import { fmtMinutes, fromLocalInput, toLocalInput } from "./dates";

  let {
    task,
    onSave,
    onDelete,
    onClose,
  }: {
    task: TaskDto;
    onSave: (t: TaskDto, allowPlaintext: boolean) => Promise<void>;
    onDelete: (uid: string) => Promise<void>;
    onClose: () => void;
  } = $props();

  // Editable copy of the task as it was when the dialog opened.
  const initial = untrack(() => task);
  let t = $state({ ...initial });
  let due = $state(toLocalInput(initial.due));
  let earliest = $state(toLocalInput(initial.earliest));
  let hours = $state(Math.floor(initial.duration_min / 60));
  let minutes = $state(initial.duration_min % 60);
  let titleInput: HTMLInputElement;
  onMount(() => titleInput.focus());
  let busy = $state(false);
  let error = $state("");
  let confirmPlain = $state(false);

  const isNew = initial.uid === "";
  const priorities = [
    { v: 1, label: "task.p1" as Key },
    { v: 3, label: "task.p2" as Key },
    { v: 5, label: "task.p3" as Key },
    { v: 7, label: "task.p4" as Key },
    { v: 0, label: "task.pNone" as Key },
  ];
  const chunks = [15, 30, 45, 60, 90, 120, 180, 240];

  async function save() {
    error = "";
    const out: TaskDto = {
      ...t,
      duration_min: hours * 60 + minutes,
      due: fromLocalInput(due),
      earliest: fromLocalInput(earliest),
    };
    const newlyPlain = !out.encrypt && (isNew || initial.encrypt);
    if (newlyPlain && !confirmPlain) {
      confirmPlain = true;
      return;
    }
    busy = true;
    try {
      await onSave(out, newlyPlain);
      onClose();
    } catch (e) {
      error = String(e);
      confirmPlain = false;
    } finally {
      busy = false;
    }
  }

  async function remove() {
    busy = true;
    try {
      await onDelete(initial.uid);
      onClose();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === "Escape") onClose();
    if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) save();
  }
</script>

<svelte:window onkeydown={onKey} />

<div class="backdrop" role="presentation" onclick={onClose}></div>
<div class="dialog" role="dialog" aria-modal="true" aria-label={isNew ? tr("task.new") : tr("task.edit")}>
  <input class="title" placeholder={tr("task.titlePlaceholder")} aria-label={tr("event.title")} bind:value={t.title} bind:this={titleInput} />

  <div class="rows">
    <span class="lbl" id="task-prio">{tr("task.priority")}</span>
    <div class="seg" role="radiogroup" aria-labelledby="task-prio">
      {#each priorities as p (p.v)}
        <button role="radio" aria-checked={t.priority === p.v} class:on={t.priority === p.v} onclick={() => (t.priority = p.v)}>{tr(p.label)}</button>
      {/each}
    </div>

    <span class="lbl" id="task-effort">{tr("task.effort")}</span>
    <div class="inline" role="group" aria-labelledby="task-effort">
      <input type="number" min="0" max="200" bind:value={hours} aria-label={tr("task.effortHours")} /> <span aria-hidden="true">h</span>
      <input type="number" min="0" max="59" step="15" bind:value={minutes} aria-label={tr("task.effortMinutes")} /> <span aria-hidden="true">min</span>
      {#if !isNew}<span class="hint">{#if initial.worked_min > 0}{tr("task.worked", { time: fmtMinutes(initial.worked_min) })} · {/if}{tr("task.planned", { time: fmtMinutes(initial.planned_min) })}</span>{/if}
    </div>

    <span class="lbl" id="task-chunk">{tr("task.chunk")}</span>
    <div class="inline" role="group" aria-labelledby="task-chunk">
      <select bind:value={t.min_chunk_min} aria-label={tr("task.chunkMin")}>
        {#each chunks as c (c)}<option value={c}>{fmtMinutes(c)}</option>{/each}
      </select>
      {tr("task.to")}
      <select bind:value={t.max_chunk_min} aria-label={tr("task.chunkMax")}>
        {#each chunks as c (c)}<option value={c}>{fmtMinutes(c)}</option>{/each}
      </select>
    </div>

    <label class="lbl" for="task-due">{tr("task.deadline")}</label>
    <div class="inline">
      <input id="task-due" type="datetime-local" bind:value={due} />
      {#if due}<button class="link" onclick={() => (due = "")} aria-label={tr("task.removeDeadline")}>{tr("common.remove")}</button>{/if}
    </div>

    <label class="lbl" for="task-earliest">{tr("task.earliest")}</label>
    <div class="inline">
      <input id="task-earliest" type="datetime-local" bind:value={earliest} />
      {#if earliest}<button class="link" onclick={() => (earliest = "")} aria-label={tr("task.removeEarliest")}>{tr("common.remove")}</button>{/if}
    </div>

    <span class="lbl" id="task-account">{tr("event.calendar")}</span>
    <div class="seg" role="radiogroup" aria-labelledby="task-account">
      {#each accounts.list as a (a.account)}
        <button role="radio" aria-checked={t.account === a.account} class:on={t.account === a.account} onclick={() => (t.account = a.account)}>
          <i class="dot" style={accountStyle(a.account)} aria-hidden="true"></i>{accountLabel(a.account)}
        </button>
      {/each}
    </div>

    <label class="lbl" for="task-notes">{tr("event.notes")}</label>
    <textarea id="task-notes" rows="3" bind:value={t.notes}></textarea>

    <span class="lbl" id="task-google">{tr("event.atGoogle")}</span>
    <div class="inline">
      <label class="toggle">
        <input type="checkbox" bind:checked={t.encrypt} aria-describedby="task-google" />
        {t.encrypt ? tr("common.encrypted") : tr("common.plaintext")}
      </label>
      {#if !t.encrypt}<span class="warn" role="alert">{tr("task.plainWarn")}</span>{/if}
    </div>

    {#if !isNew}
      <span class="lbl" id="task-status">{tr("task.status")}</span>
      <label class="toggle"><input type="checkbox" bind:checked={t.done} aria-describedby="task-status" /> {tr("task.done")}</label>
    {/if}
  </div>

  {#if confirmPlain}
    <div class="confirm" role="alertdialog" aria-label={tr("event.confirmLabel")}>
      <strong>{tr("event.plainConfirm")}</strong>
      {tr("task.plainConfirmText")}
      <div class="actions">
        <button class="btn" onclick={() => (confirmPlain = false)}>{tr("common.cancel")}</button>
        <button class="btn primary danger-bg" onclick={save} disabled={busy}>{tr("common.yesPlaintext")}</button>
      </div>
    </div>
  {/if}

  {#if error}<div class="error" role="alert">{error}</div>{/if}

  <div class="actions">
    {#if !isNew}<button class="btn danger" onclick={remove} disabled={busy}>{tr("common.delete")}</button>{/if}
    <span class="spacer"></span>
    <button class="btn" onclick={onClose}>{tr("common.cancel")}</button>
    <button class="btn primary" onclick={save} disabled={busy || !t.title.trim()}>{tr("common.save")}</button>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgb(0 0 0 / 32%);
    z-index: 20;
  }
  .dialog {
    position: fixed;
    z-index: 21;
    top: 50%;
    left: 50%;
    transform: translate(-50%, -50%);
    width: min(560px, calc(100vw - 32px));
    max-height: calc(100vh - 48px);
    overflow-y: auto;
    background: var(--surface);
    border-radius: 16px;
    box-shadow: var(--shadow);
    padding: 20px 24px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }
  .title {
    font-size: 22px;
    border: 0;
    border-bottom: 1px solid var(--line);
    border-radius: 0;
    padding: 6px 2px;
  }
  .title:focus {
    outline: 0;
    border-bottom: 2px solid var(--accent);
  }
  .rows {
    display: grid;
    grid-template-columns: 110px 1fr;
    gap: 12px 14px;
    align-items: center;
  }
  .rows > .lbl {
    color: var(--text-soft);
    font-size: 13px;
  }
  .inline {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .inline input[type="number"] {
    width: 64px;
  }
  .seg {
    display: inline-flex;
    flex-wrap: wrap;
    border: 1px solid var(--line);
    /* Not a pill: when the choices wrap, a pill becomes an oval. */
    border-radius: 16px;
    overflow: hidden;
    width: fit-content;
  }
  .seg button {
    border: 0;
    background: transparent;
    padding: 6px 12px;
    font-size: 13px;
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .seg button + button {
    border-left: 1px solid var(--line);
  }
  .seg button.on {
    background: var(--accent-soft);
    font-weight: 600;
  }
  .dot {
    width: 10px;
    height: 10px;
    border-radius: 50%;
    display: inline-block;
  }
  .dot {
    background: var(--acc, var(--cal-0));
  }
  .hint {
    color: var(--text-soft);
    font-size: 12px;
  }
  .toggle {
    display: inline-flex;
    gap: 6px;
    align-items: center;
  }
  .warn {
    color: var(--danger);
    font-size: 12px;
  }
  .link {
    border: 0;
    background: none;
    color: var(--accent);
    padding: 0;
    font-size: 12px;
  }
  .confirm {
    background: var(--danger-soft);
    color: var(--danger);
    border-radius: var(--radius);
    padding: 12px 14px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .danger-bg {
    background: var(--danger);
    border-color: var(--danger);
  }
  .error {
    background: var(--danger-soft);
    color: var(--danger);
    border-radius: var(--radius);
    padding: 8px 12px;
  }
  .actions {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .spacer {
    flex: 1;
  }
</style>
