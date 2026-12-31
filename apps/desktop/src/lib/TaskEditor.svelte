<script lang="ts">
  import { t as tr, tn as trn } from "./i18n/index.svelte";
  import type { Key } from "./i18n/en";
  import { onMount, untrack } from "svelte";
  import { api, type TaskDto } from "./api";
  import { accountLabel, accountStyle, accounts } from "./accounts.svelte";
  import Checklist from "./Checklist.svelte";
  import { withCounter } from "./counter";
  import { fmtMinutes, fromLocalInput, toLocalInput } from "./dates";
  import Dialog from "./Dialog.svelte";
  import MomentField from "./MomentField.svelte";
  import { goalLabel, mostDays } from "./tasks";

  let {
    task,
    live,
    onSave,
    onDelete,
    onClose,
    onChanged,
    categories = [],
  }: {
    task: TaskDto;
    /** The same task as the list shows it now (checklist state after clicks). */
    live: TaskDto;
    onSave: (t: TaskDto, allowPlaintext: boolean) => Promise<void>;
    onDelete: (uid: string) => Promise<void>;
    onClose: () => void;
    onChanged: () => Promise<void>;
    /** Categories already in use, to pick from. */
    categories?: string[];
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

  // Repetition: a few common rules; anything else written elsewhere is kept as is.
  const RULES: Record<string, string> = {
    daily: "FREQ=DAILY",
    weekdays: "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR",
    weekly: "FREQ=WEEKLY",
  };
  const ruleId = (r: string | null) =>
    !r ? "none" : (Object.entries(RULES).find(([, v]) => v === r)?.[0] ?? "custom");
  let repeatId = $state(ruleId(initial.repeat));
  const recurring = $derived(repeatId !== "none");

  const rule = $derived(repeatId === "none" ? null : repeatId === "custom" ? initial.repeat : RULES[repeatId]);

  // Habits: on how many days of a week it is enough; 0 is every time.
  let goalDays = $state(initial.goal_days ?? 0);
  const goals = $derived(Array.from({ length: Math.max(0, mostDays(rule) - 1) }, (_, i) => i + 1));
  const goal = $derived(goals.includes(goalDays) ? goalDays : 0);

  function onRepeat() {
    // A repeating task needs a window; suggest today 07:00–21:00.
    if (repeatId !== "none" && !earliest && !due) {
      const d = new Date();
      d.setHours(7, 0, 0, 0);
      earliest = toLocalInput(d.toISOString());
      d.setHours(21, 0, 0, 0);
      due = toLocalInput(d.toISOString());
    }
  }

  // A counter for each day, written into the notes when it is added.
  let countTarget = $state<number | null>(null);
  let countWhat = $state("");
  const countReady = $derived(!!countTarget && Number.isInteger(countTarget) && countTarget > 0 && countTarget <= 100000 && !!countWhat.trim());
  function addCounter() {
    if (!countReady) return;
    t.notes = withCounter(t.notes, countTarget!, countWhat);
    countTarget = null;
    countWhat = "";
  }

  const error2 = (e: unknown) => (error = String(e));

  // "About this much left" for the whole task (plain tasks only).
  let leftInput = $state("");
  const leftNow = $derived(Math.max(0, live.duration_min - live.worked_min));
  const linesLeft = $derived(live.checklist.remaining_min);
  function parseLeft(s: string): number | null {
    const v = s.trim().toLowerCase().replace(",", ".");
    if (/^\d+(\.\d+)?h?$/.test(v)) return Math.round(parseFloat(v) * 60);
    const m = /^(?:(\d+)h)?\s*(?:(\d+)m(?:in)?)?$/.exec(v);
    if (m && (m[1] || m[2])) return Number(m[1] ?? 0) * 60 + Number(m[2] ?? 0);
    return null;
  }
  async function setLeft(left: number | null) {
    if (left === null || left <= 0) {
      error = tr("checklist.leftInvalid");
      return;
    }
    try {
      await api.setRemaining(initial.uid, left);
      leftInput = "";
      // Keep the effort fields in step with what was just set.
      const total = live.worked_min + left;
      [hours, minutes] = [Math.floor(total / 60), total % 60];
      await onChanged();
    } catch (e) {
      error2(e);
    }
  }

  async function save() {
    error = "";
    // Filled in but not added: it is meant. Half of it must not vanish unnoticed.
    if (recurring && !countReady && (countTarget != null || countWhat.trim())) {
      error = tr("task.countIncomplete");
      return;
    }
    if (recurring) addCounter();
    if (recurring && (!earliest || !due)) {
      error = tr("task.windowNeeded");
      return;
    }
    const out: TaskDto = {
      ...t,
      duration_min: hours * 60 + minutes,
      due: fromLocalInput(due),
      earliest: fromLocalInput(earliest),
      repeat: rule,
      goal_days: goal || null,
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

</script>

{#snippet footer()}
  {#if confirmPlain}
    <div class="confirm" role="alertdialog" aria-label={tr("event.confirmLabel")}>
      <strong>{tr("event.plainConfirm")}</strong>
      {tr("task.plainConfirmText")}
      <div class="actions">
        <button class="btn" onclick={() => (confirmPlain = false)}>{tr("common.cancel")}</button>
        <button class="btn primary danger" onclick={save} disabled={busy}>{tr("common.yesPlaintext")}</button>
      </div>
    </div>
  {:else}
    {#if !isNew}<button class="btn text danger" onclick={remove} disabled={busy}>{tr("common.delete")}</button>{/if}
    <span class="spacer"></span>
    <button class="btn text" onclick={onClose}>{tr("common.cancel")}</button>
    <button class="btn primary" onclick={save} disabled={busy || !t.title.trim()}>{tr("common.save")}</button>
  {/if}
{/snippet}

<Dialog label={isNew ? tr("task.new") : tr("task.edit")} title={isNew ? tr("task.new") : tr("task.edit")} width={640} full {onClose} onSubmit={() => t.title.trim() && save()} {footer}>
  <input class="headline" placeholder={tr("task.titlePlaceholder")} aria-label={tr("event.title")} bind:value={t.title} bind:this={titleInput} />

  <div class="rows">
    <span class="lbl" id="task-prio">{tr("task.priority")}</span>
    <div class="inline" role="radiogroup" aria-labelledby="task-prio">
      {#each priorities as p (p.v)}
        <button class={["option", { on: t.priority === p.v }]} role="radio" aria-checked={t.priority === p.v} onclick={() => (t.priority = p.v)}>{tr(p.label)}</button>
      {/each}
    </div>

    <span class="lbl" id="task-effort">{tr("task.effort")}</span>
    <div class="inline" role="group" aria-labelledby="task-effort">
      <input type="number" min="0" max="200" bind:value={hours} aria-label={tr("task.effortHours")} /> <span aria-hidden="true">h</span>
      <input type="number" min="0" max="59" step="15" bind:value={minutes} aria-label={tr("task.effortMinutes")} /> <span aria-hidden="true">min</span>
      {#if !isNew && live.worked_min > 0}<span class="hint">{tr("task.worked", { time: fmtMinutes(live.worked_min) })}</span>{/if}
    </div>

    {#if !live.group}
      <label class="lbl" for="task-category">{tr("task.category")}</label>
      <div class="inline">
        <input id="task-category" list="task-categories" bind:value={t.category} placeholder={tr("task.categoryHint")} maxlength="60" />
        <datalist id="task-categories">
          {#each categories as c (c)}<option value={c}></option>{/each}
        </datalist>
      </div>
    {/if}

    {#if !isNew && !recurring}
      <span class="lbl"></span>
      <span class="hint">{live.day ? tr("task.committedTo", { day: new Date(live.day + "T12:00").toLocaleDateString() }) : tr("task.notCommitted")}</span>
    {/if}

    {#if !isNew && !recurring}
      <label class="lbl" for="task-left">{tr("task.left")}</label>
      <div class="inline">
        <form class="inline" onsubmit={(e) => { e.preventDefault(); setLeft(parseLeft(leftInput)); }}>
          <input id="task-left" size="6" placeholder={fmtMinutes(leftNow)} bind:value={leftInput} aria-label={tr("task.leftLabel")} />
          <button class="btn small" type="submit" disabled={!leftInput.trim()}>{tr("task.leftSet")}</button>
        </form>
        {#if linesLeft > leftNow}
          <span class="warn-soft">{tr("task.linesMore", { lines: fmtMinutes(linesLeft), left: fmtMinutes(leftNow) })}</span>
          <button class="link" onclick={() => setLeft(linesLeft)}>{tr("task.raiseTo", { time: fmtMinutes(linesLeft) })}</button>
        {/if}
      </div>
    {/if}

    <label class="lbl" for="task-repeat">{tr("task.repeat")}</label>
    <select id="task-repeat" bind:value={repeatId} onchange={onRepeat}>
      <option value="none">{tr("task.repeatNone")}</option>
      <option value="daily">{tr("task.repeatDaily")}</option>
      <option value="weekdays">{tr("task.repeatWeekdays")}</option>
      <option value="weekly">{tr("task.repeatWeekly")}</option>
      {#if initial.repeat && ruleId(initial.repeat) === "custom"}<option value="custom">{tr("task.repeatCustom")}: {initial.repeat}</option>{/if}
    </select>

    {#if recurring}
      <span class="lbl" id="task-window">{tr("task.window")}</span>
      <div class="inline" role="group" aria-labelledby="task-window">
        <MomentField value={earliest} label={tr("task.windowFrom")} time="07:00" onChange={(v) => (earliest = v)} />
        {tr("task.to")}
        <MomentField value={due} label={tr("task.windowTo")} time="21:00" onChange={(v) => (due = v)} />
        <span class="hint">{tr("task.windowHint")}</span>
      </div>

      {#if goals.length}
        <label class="lbl" for="task-goal">{tr("task.goal")}</label>
        <div class="inline">
          <select id="task-goal" value={goal} onchange={(e) => (goalDays = Number(e.currentTarget.value))}>
            <option value={0}>{tr("task.goalAlways")}</option>
            {#each goals as n (n)}<option value={n}>{trn("task.goalDays", n)}</option>{/each}
          </select>
          {#if goal}
            {#if live.goal && goal === initial.goal_days}<span>{goalLabel(live.goal)}</span>{/if}
            <span class="hint">{tr("task.goalHint")}</span>
          {/if}
        </div>
      {/if}

      <span class="lbl" id="task-count">{tr("task.count")}</span>
      <div class="inline" role="group" aria-labelledby="task-count">
        <input type="number" min="1" max="100000" step="1" bind:value={countTarget} placeholder="60" aria-label={tr("task.countTarget")} />
        <input bind:value={countWhat} placeholder={tr("task.countWhat")} aria-label={tr("task.countWhatLabel")} maxlength="60" />
        <button class="btn small" type="button" onclick={addCounter} disabled={!countReady}>{tr("task.countAdd")}</button>
        <span class="hint">{tr("task.countHint")}</span>
      </div>
    {:else}
      <span class="lbl">{tr("task.deadline")}</span>
      <MomentField value={due} label={tr("task.deadline")} empty={tr("task.noDeadline")} time="18:00" onChange={(v) => (due = v)} />

      <span class="lbl">{tr("task.earliest")}</span>
      <MomentField value={earliest} label={tr("task.earliest")} empty={tr("task.anyTime")} time="08:00" onChange={(v) => (earliest = v)} />
    {/if}

    <span class="lbl" id="task-account">{tr("event.calendar")}</span>
    <div class="inline" role="radiogroup" aria-labelledby="task-account">
      {#each accounts.list as a (a.account)}
        <button class={["option", { on: t.account === a.account }]} role="radio" aria-checked={t.account === a.account} onclick={() => (t.account = a.account)}>
          <i class="dot" style={accountStyle(a.account)} aria-hidden="true"></i>{accountLabel(a.account)}
        </button>
      {/each}
    </div>

    {#if !isNew && (live.checklist.lines.length || live.checklist.error)}
      <span class="lbl">{tr("task.checklist")}{#if recurring}<br /><small>{tr("task.today")}</small>{/if}</span>
      <Checklist
        checklist={live.checklist}
        onStep={async (key, delta) => {
          await api.checkLine(live.work_uid, key, delta);
          await onChanged();
        }}
        onLeft={async (key, minutes) => {
          await api.setLineRemaining(live.work_uid, key, minutes);
          await onChanged();
        }}
        onError={error2}
      />
    {/if}

    <label class="lbl" for="task-notes">{tr("event.notes")}</label>
    <div class="notes">
      <textarea id="task-notes" rows="5" bind:value={t.notes}></textarea>
      <span class="hint">{tr("task.notesHint")}</span>
    </div>

    <span class="lbl" id="task-google">{tr("event.atGoogle")}</span>
    <div class="inline">
      <label class="toggle">
        <input type="checkbox" class="switch" bind:checked={t.encrypt} aria-describedby="task-google" />
        {t.encrypt ? tr("common.encrypted") : tr("common.plaintext")}
      </label>
      {#if !t.encrypt}<span class="warn" role="alert">{tr("task.plainWarn")}</span>{/if}
    </div>

    {#if !isNew}
      <span class="lbl" id="task-status">{tr("task.status")}</span>
      <label class="toggle"><input type="checkbox" bind:checked={t.done} aria-describedby="task-status" /> {tr("task.done")}</label>
    {/if}
  </div>

  {#if error}<div class="error" role="alert">{error}</div>{/if}
</Dialog>

<style>
  .rows {
    display: grid;
    grid-template-columns: 120px minmax(0, 1fr);
    gap: 14px;
    align-items: start;
  }
  .rows > .lbl {
    color: var(--text-soft);
    font-weight: 600;
    font-size: 13px;
    padding-top: 9px;
  }
  .inline {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .inline input[type="number"] {
    width: 72px;
  }
  .dot {
    width: 12px;
    height: 12px;
    border-radius: 4px;
    background: var(--acc, var(--cal-0));
  }
  .hint,
  .warn-soft {
    color: var(--text-soft);
    font-size: 13px;
  }
  .toggle {
    display: inline-flex;
    gap: 10px;
    align-items: center;
    min-height: 36px;
  }
  .warn {
    color: var(--danger);
    font-size: 13px;
  }
  .notes {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .notes textarea {
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 13px;
    resize: vertical;
    padding: 12px 14px;
  }
  .small {
    padding: 6px 14px;
    font-size: 13px;
  }
  .link {
    border: 0;
    background: none;
    color: var(--accent);
    padding: 0;
    font-size: 13px;
    font-weight: 600;
  }
  .confirm {
    flex: 1;
    background: var(--danger-soft);
    color: var(--danger);
    border-radius: 18px;
    padding: 14px 18px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .confirm .btn:not(.primary) {
    color: var(--text);
  }
  .error {
    background: var(--danger-soft);
    color: var(--danger);
    border-radius: var(--radius);
    padding: 10px 14px;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .spacer {
    flex: 1;
  }
  @media (max-width: 760px) {
    .rows {
      grid-template-columns: minmax(0, 1fr);
      gap: 8px;
    }
    .rows > .lbl {
      padding-top: 8px;
    }
    .rows > .lbl:empty {
      display: none;
    }
    .option {
      min-height: 44px;
    }
  }
</style>
