<script lang="ts">
  import { t, tn } from "./i18n/index.svelte";
  import { onMount, untrack } from "svelte";
  import type { Key } from "./i18n/en";
  import { api, type EventDto } from "./api";
  import { accountLabel, accountStyle, accounts, accountWithProvider } from "./accounts.svelte";
  import EventDetails from "./EventDetails.svelte";
  import NativeRemove from "./NativeRemove.svelte";
  import {
    build,
    defaultForm,
    describeRule,
    matchSuggestion,
    parse as parseRule,
    suggestions,
    type RuleForm,
  } from "./rrule";
  import { fromDateInput, fromLocalInput, toDateInput, toLocalInput } from "./dates";
  import Dialog from "./Dialog.svelte";
  import Icon from "./Icon.svelte";
  import { REMINDERS, readReminder, writeReminder } from "./reminder";
  import RepeatEditor from "./RepeatEditor.svelte";
  import SpanField from "./SpanField.svelte";
  import { dateOf, timeOf, type Span } from "./when";
  import Checklist from "./Checklist.svelte";
  import { cycleAlso, newInvitation, newPlaintextTargets, normalizeAlso } from "./also";
  import type { InviteMode } from "./api";
  import PeoplePicker from "./PeoplePicker.svelte";

  let {
    event,
    onSave,
    onDelete,
    onClose,
    deleting = false,
    meeting = false,
    onMeeting,
  }: {
    event: EventDto;
    /** Opened to delete: asks at once which events of the series. */
    deleting?: boolean;
    /** `onlyThis`: opened at one occurrence of a series, change just that one. */
    onSave: (e: EventDto, allowPlaintext: boolean, onlyThis: boolean) => Promise<void>;
    onDelete: (event: EventDto, onlyThis: boolean) => Promise<void>;
    onClose: () => void;
    /** It belongs to a meeting that schedules itself. */
    meeting?: boolean;
    /** Opens that rule, or a new one made from what was typed here. */
    onMeeting?: (draft: EventDto) => void;
  } = $props();

  const initial = untrack(() => event);
  let e = $state({
    ...initial,
    also: [...(initial.also ?? [])],
    attendees: [...(initial.attendees ?? [])],
    invite: (initial.invite ?? "private") as InviteMode,
  });
  const MODES: InviteMode[] = ["private", "neutral", "open", "open-details"];
  /** The invitation newly shows more: the confirmation says what provider and guests see. */
  let confirmInvite = $state<Exclude<InviteMode, "private"> | null>(null);
  let allDay = $state(initial.all_day);
  /** Whole days: the last day is included here, but stored with an exclusive end. */
  let span = $state<Span>({
    start: toLocalInput(initial.start),
    end: toLocalInput(initial.all_day ? new Date(Date.parse(initial.end) - 1).toISOString() : initial.end),
  });

  function toggleAllDay() {
    allDay = !allDay;
    // From whole days to times: the start of a day is rarely meant.
    if (!allDay && timeOf(span.start) === "00:00") span = { start: `${dateOf(span.start)}T09:00`, end: `${dateOf(span.start)}T10:00` };
  }
  let busy = $state(false);
  let error = $state("");
  let confirmPlain = $state(false);
  /** Calendars that would get plaintext for the first time, named in the confirmation. */
  let plainTargets = $state<string[]>([]);
  /** "Work: Projects (Google, kim@example.org), …": which calendars get the plaintext. */
  const targetNames = $derived(plainTargets.map(accountWithProvider).join(", "));
  /** Of those, the ones this device cannot confirm: it does not know which calendar that is. */
  const elsewhere = $derived(plainTargets.filter((a) => accounts.list.find((x) => x.account === a)?.bound === false));
  /** The user's other calendars, for "also in". */
  const others = $derived(accounts.list.filter((a) => a.account !== e.account));
  function alsoState(account: string): "off" | "busy" | "details" {
    const a = e.also.find((x) => x.account === account);
    return !a ? "off" : a.details ? "details" : "busy";
  }
  let titleInput: HTMLInputElement;
  onMount(() => titleInput.focus());

  const isNew = initial.uid === "";

  // The checklist of this occurrence, reloaded after every click.
  let checklist = $state(initial.checklist ?? { lines: [], error: null, remaining_min: 0 });
  const at = initial.occurrence ?? initial.start;
  async function reloadChecklist() {
    const fresh = await api.getEvent(initial.uid, initial.occurrence ?? null);
    if (fresh.checklist) checklist = fresh.checklist;
  }
  /** Opened at one occurrence of a series: save and delete ask "this one or all?" like Google Calendar. */
  const isOccurrence = !!initial.occurrence && !!initial.repeat;
  let scopeAsk = $state<"save" | "delete" | null>(untrack(() => deleting) ? "delete" : null);
  /** The answer, kept while a plaintext confirmation follows. */
  let onlyThis: boolean | null = null;

  function chooseScope(only: boolean) {
    onlyThis = only;
    const what = scopeAsk;
    scopeAsk = null;
    if (what === "save") save();
    else remove();
  }
  /** A Google event the user may change: title, time, availability and location here; the rest stays Google's. */
  const google = initial.origin === "google";
  /** A group event someone else hosts: answered. Another title, time, place or notes go to the host as a suggestion. */
  const guestOnly = !!initial.host_other;
  let answer = $state(initial.my_answer ?? "");
  async function reply(status: "ACCEPTED" | "TENTATIVE" | "DECLINED") {
    error = "";
    try {
      await api.answerEvent(initial.uid, status);
      answer = status;
    } catch (err) {
      error = String(err);
    }
  }
  /** The chosen calendar is a group: guests from it are invited encrypted. */
  const inGroup = $derived(!!accounts.list.find((a) => a.account === e.account)?.group);
  // Repetition like Google Calendar: suggestions follow the start date.
  const startDate = $derived(allDay ? fromDateInput(dateOf(span.start)) : new Date(span.start || initial.start));
  const options = $derived(suggestions(startDate));
  const initialStart = new Date(initial.start);
  /** "none", a suggestion id, or "custom". */
  let repeatId = $state(initial.repeat ? (matchSuggestion(initial.repeat, initialStart) ?? "custom") : "none");
  let custom = $state<RuleForm>(
    (initial.repeat && parseRule(initial.repeat, initialStart)) || defaultForm(initialStart),
  );
  /** A rule the form cannot show stays as it is until the form is touched. */
  const raw = initial.repeat && !parseRule(initial.repeat, initialStart) ? initial.repeat : "";
  let customTouched = $state(false);

  // A suggestion that does not exist for the new start (e.g. "last Tuesday") falls back.
  $effect(() => {
    if (repeatId !== "none" && repeatId !== "custom" && !options.some((o) => o.id === repeatId)) {
      repeatId = options.find((o) => o.id.startsWith("monthly"))?.id ?? "custom";
    }
  });

  function currentRule(): string {
    if (repeatId === "none") return "";
    if (repeatId === "custom") return raw && !customTouched ? raw : build(custom, startDate);
    return options.find((o) => o.id === repeatId)?.rrule ?? "";
  }

  /** The few choices everyone needs; anything else is "custom". */
  const chosen = $derived(repeatId.startsWith("monthly") ? "monthly" : repeatId);
  const REPEATS = [
    ["none", "rrule.once"],
    ["daily", "rrule.each.DAILY"],
    ["weekly", "rrule.each.WEEKLY"],
    ["weekdays", "rrule.workdays"],
    ["monthly", "rrule.each.MONTHLY"],
    ["yearly", "rrule.each.YEARLY"],
  ] as const;
  function setRepeat(id: string) {
    repeatId = id === "monthly" ? (options.find((o) => o.id.startsWith("monthly"))?.id ?? "custom") : id;
  }

  /** The page for a rule of one's own: a copy, taken over with "Apply". */
  let ruleDraft = $state<RuleForm | null>(null);
  function openRule() {
    ruleDraft = { ...(parseRule(currentRule(), startDate) ?? custom) };
  }
  function applyRule() {
    if (!ruleDraft) return;
    custom = $state.snapshot(ruleDraft);
    customTouched = true;
    repeatId = matchSuggestion(build(custom, startDate), startDate) ?? "custom";
    ruleDraft = null;
  }

  const reminder = $derived(readReminder(e.notes));
  /** What is typed so far, with the times as they are saved. */
  function draft(): EventDto {
    let out: EventDto;
    if (allDay) {
      const s = fromDateInput(dateOf(span.start));
      const last = fromDateInput(dateOf(span.end));
      const after = new Date(last.getFullYear(), last.getMonth(), last.getDate() + 1);
      out = { ...e, all_day: true, start: s.toISOString(), end: after.toISOString() };
    } else {
      out = { ...e, all_day: false, start: fromLocalInput(span.start) ?? "", end: fromLocalInput(span.end) ?? "" };
    }
    return out;
  }

  async function save() {
    error = "";
    const out = draft();
    out.repeat = currentRule();
    // A group event reaches every member, so it has no further calendars of one of them.
    out.also = google || inGroup ? [] : normalizeAlso(e.also, out.account);
    // Without guests (or for a series) there is nobody to send an invitation to.
    // In a group, guests are invited encrypted (no native invitation).
    if (!out.attendees?.length || out.repeat || inGroup) out.invite = "private";
    // A changed repetition always concerns the whole series.
    // A guest suggests a change to the event as the host has it: the whole series.
    if (isOccurrence && !guestOnly && onlyThis === null && out.repeat === initial.repeat) {
      scopeAsk = "save";
      return;
    }
    // Plaintext for a calendar that had none from this event: confirm, naming who reads it.
    const newTargets = google || guestOnly ? [] : newPlaintextTargets(isNew ? null : initial, out);
    const newlyPlain = newTargets.length > 0;
    if (newlyPlain && !confirmPlain) {
      plainTargets = newTargets;
      const mode = out.invite ?? "private";
      confirmInvite = mode !== "private" && newInvitation(isNew ? null : initial, out) ? mode : null;
      confirmPlain = true;
      return;
    }
    busy = true;
    try {
      await onSave(out, newlyPlain, onlyThis ?? false);
      onClose();
    } catch (err) {
      error = String(err);
      confirmPlain = false;
      onlyThis = null;
    } finally {
      busy = false;
    }
  }

  async function remove() {
    if (isOccurrence && onlyThis === null) {
      scopeAsk = "delete";
      return;
    }
    busy = true;
    try {
      await onDelete(initial, onlyThis ?? false);
      onClose();
    } catch (err) {
      error = String(err);
      onlyThis = null;
    } finally {
      busy = false;
    }
  }

</script>

{#snippet footer()}
  {#if ruleDraft}
    <button class="btn text" onclick={() => (ruleDraft = null)}>{t("common.cancel")}</button>
    <button class="btn primary" onclick={applyRule}>{t("rrule.apply")}</button>
  {:else if confirmPlain}
    <div class="confirm" role="alertdialog" aria-label={t("event.confirmLabel")}>
      <strong>{t("event.plainConfirm")}</strong>
      {#if confirmInvite}{t(`event.inviteConfirm.${confirmInvite}`, { n: e.attendees.length })}{/if}
      {t("event.plainConfirmTargets", { calendars: targetNames })}
      {#if elsewhere.length}{t("event.plainElsewhere", { calendars: elsewhere.map(accountLabel).join(", ") })}{/if}
      <div class="actions">
        <button class="btn" onclick={() => (confirmPlain = false)}>{t("common.cancel")}</button>
        <button class="btn primary danger" onclick={save} disabled={busy}>{t("common.yesPlaintext")}</button>
      </div>
    </div>
  {:else if scopeAsk}
    <div class="confirm scope" role="alertdialog" aria-label={t("event.scopeLabel")}>
      <strong>{t(scopeAsk === "save" ? "event.scopeSave" : "event.scopeDelete")}</strong>
      <div class="actions">
        <button class="btn text" onclick={() => (scopeAsk = null)}>{t("common.cancel")}</button>
        <span class="spacer"></span>
        <button class="btn" onclick={() => chooseScope(false)} disabled={busy}>{t("event.scopeAll")}</button>
        <button class="btn primary" onclick={() => chooseScope(true)} disabled={busy}>{t("event.scopeThis")}</button>
      </div>
    </div>
  {:else}
    {#if !isNew && !google && !guestOnly}<button class="btn text danger" onclick={remove} disabled={busy}>{t("common.delete")}</button>{/if}
    {#if google}<NativeRemove event={initial} {busy} onRemove={remove} />{/if}
    <span class="spacer"></span>
    <button class="btn text" onclick={onClose}>{t("common.cancel")}</button>
    <button class="btn primary" onclick={save} disabled={busy || !e.title.trim()}>{t(guestOnly ? "event.suggest" : "common.save")}</button>
  {/if}
{/snippet}

<Dialog
  label={google ? t("event.googleTitle") : isNew ? t("event.new") : t("event.edit")}
  title={ruleDraft ? t("rrule.customTitle") : google ? t("event.googleTitle") : isNew ? t("event.new") : t("event.edit")}
  width={ruleDraft ? 540 : 640}
  full
  {onClose}
  onBack={ruleDraft ? () => (ruleDraft = null) : undefined}
  onSubmit={() => !ruleDraft && e.title.trim() && save()}
  {footer}
>
  {#if ruleDraft}
    <RepeatEditor form={ruleDraft} start={startDate} onChange={(f) => (ruleDraft = f)} />
  {/if}
  <!-- Stays in place behind the page for the rule, with everything typed. -->
  <div class="rows" hidden={!!ruleDraft}>
    {#if google}<p class="hint">{t("event.fromGoogle")}</p>{/if}
    {#if meeting && onMeeting}
      <div class="belongs"><span>{t("meeting.belongs")}</span><button type="button" class="btn small" onclick={() => onMeeting(draft())}>{t("meeting.open")}</button></div>
    {/if}
    {#if guestOnly}
      <div class="answer" role="group" aria-label={t("event.answer")}>
        <span>{t("event.guestOnly")}</span>
        <div class="line" role="radiogroup" aria-label={t("event.answer")}>
          {#each [["ACCEPTED", "event.answerYes"], ["TENTATIVE", "event.answerMaybe"], ["DECLINED", "event.answerNo"]] as [st, key] (st)}
            <button class={["option", { on: answer === st }]} role="radio" aria-checked={answer === st} onclick={() => reply(st as "ACCEPTED")}>{t(key as "event.answerYes")}</button>
          {/each}
        </div>
      </div>
    {/if}
    <input class="headline" placeholder={t("event.titlePlaceholder")} aria-label={t("event.title")} bind:value={e.title} bind:this={titleInput} />

    <div class="row">
      <span class="ic"><Icon name="clock" size={22} /></span>
      <div class="col">
        <SpanField {span} {allDay} onChange={(next) => (span = next)} />
        <label class="toggle"><input type="checkbox" checked={allDay} onchange={toggleAllDay} /> {t("event.allDay")}</label>
        {#if !google && !guestOnly}
          <div class="line" role="radiogroup" aria-label={t("event.repeat")}>
            {#each REPEATS as [id, label] (id)}
              <button class={["option", { on: chosen === id }]} role="radio" aria-checked={chosen === id} onclick={() => setRepeat(id)}>{t(label)}</button>
            {/each}
            <button class={["option", { on: chosen === "custom" }]} role="radio" aria-checked={chosen === "custom"} onclick={openRule}>{t("rrule.custom")}</button>
          </div>
          {#if repeatId !== "none"}<span class="hint">{describeRule(currentRule(), startDate)}</span>{/if}
        {/if}
      </div>
    </div>

    {#if !google && !guestOnly}
      <div class="row">
        <span class="ic"><Icon name="calendar" size={22} /></span>
        <div class="col">
          <div class="line" role="radiogroup" aria-label={t("event.calendar")}>
            {#each accounts.list as a (a.account)}
              <button class={["option", { on: e.account === a.account }]} role="radio" aria-checked={e.account === a.account} onclick={() => (e.account = a.account)}><i class="dot" style={accountStyle(a.account)} aria-hidden="true"></i>{accountLabel(a.account)}</button>
            {/each}
          </div>
          {#if others.length && !inGroup}
            <span class="lbl" id="ev-also">{t("event.also")}</span>
            <div class="line" role="group" aria-labelledby="ev-also" aria-describedby="ev-also-hint">
              {#each others as a (a.account)}
                {const st = $derived(alsoState(a.account))}
                <button
                  type="button"
                  class={["option", { on: st !== "off", details: st === "details" }]}
                  aria-pressed={st !== "off"}
                  aria-label={`${accountLabel(a.account)}: ${t(`event.also.${st}`)}`}
                  onclick={() => (e.also = cycleAlso(e.also, a.account))}
                ><i class="dot" style={accountStyle(a.account)} aria-hidden="true"></i>{accountLabel(a.account)}{#if st !== "off"}<small>{t(`event.also.${st}`)}</small>{/if}</button>
              {/each}
            </div>
            <span class="hint" id="ev-also-hint">{t("event.alsoHint")}</span>
            {#if e.also.some((x) => x.details && x.account !== e.account)}<span class="warn" role="alert">{t("event.alsoWarn")}</span>{/if}
          {/if}
        </div>
      </div>
    {/if}

    <div class="row">
      <span class="ic"><Icon name="place" size={22} /></span>
      <input class="grow" placeholder={t("event.location")} aria-label={t("event.location")} bind:value={e.location} />
    </div>

    {#if !google && !guestOnly}
      <div class="row">
        <span class="ic"><Icon name="people" size={22} /></span>
        <div class="col">
          <span class="lbl" id="ev-guests">{t("event.guests")}</span>
          <PeoplePicker guests={e.attendees} onChange={(next) => (e.attendees = next)} labelledby="ev-guests" />
          {#if e.attendees.length && inGroup}
            <span class="hint">{t("event.inviteGroup")}</span>
          {:else if inGroup && initial.hosted && !guestOnly}
            <label class="toggle"><input type="checkbox" bind:checked={e.whole_group} aria-describedby="ev-whole-hint" /> {t("event.wholeGroup")}</label>
            <span class="hint" id="ev-whole-hint">{t(e.whole_group ? "event.wholeGroupOn" : "event.wholeGroupOff")}</span>
          {:else if e.attendees.length}
            <div class="line" role="radiogroup" aria-label={t("event.invite")} aria-describedby="ev-invite-hint">
              {#each MODES as m (m)}
                <button
                  class={["option", { on: e.invite === m }]}
                  role="radio"
                  aria-checked={e.invite === m}
                  disabled={m !== "private" && repeatId !== "none"}
                  onclick={() => (e.invite = m)}
                >{t(`event.invite.${m}`)}</button>
              {/each}
            </div>
            {#if onMeeting && isNew}
              <button type="button" class="auto" onclick={() => onMeeting(draft())}><Icon name="clock" size={18} /><span><strong>{t("meeting.start")}</strong><small>{t("meeting.startHint")}</small></span><Icon name="right" size={18} /></button>
            {/if}
            <span class="hint" id="ev-invite-hint">{repeatId !== "none" ? t("event.inviteRecurring") : t(`event.invite.${e.invite}Hint`)}</span>
          {/if}
        </div>
      </div>

      <div class="row">
        <span class="ic"><Icon name="bell" size={22} /></span>
        <div class="col">
          <div class="line" role="radiogroup" aria-label={t("reminder.title")}>
            {#each ["none", ...REMINDERS] as const as c (c)}
              <button class={["option", { on: reminder === c }]} role="radio" aria-checked={reminder === c} onclick={() => (e.notes = writeReminder(e.notes, c))}>{t(`reminder.${c}` as Key)}</button>
            {/each}
          </div>
          {#if reminder === "other"}<span class="hint">{t("reminder.other")}</span>{/if}
        </div>
      </div>

    {/if}

    {#if !google}
      <div class="row">
        <span class="ic"><Icon name="text" size={22} /></span>
        <div class="col">
          {#if !isNew && (checklist.lines.length || checklist.error)}
            <Checklist
              {checklist}
              readonly={initial.origin === "google"}
              onStep={async (key, delta) => {
                await api.checkEventLine(initial.uid, at, key, delta);
                await reloadChecklist();
              }}
              onLeft={async (key, minutes) => {
                await api.setEventLineRemaining(initial.uid, at, key, minutes);
                await reloadChecklist();
              }}
              onError={(m) => (error = m)}
            />
          {/if}
          <textarea rows="3" placeholder={t("event.notes")} aria-label={t("event.notes")} aria-describedby="ev-notes-hint" bind:value={e.notes}></textarea>
          <span class="hint" id="ev-notes-hint">{t("event.notesHint")}</span>
        </div>
      </div>
    {/if}

    {#if !guestOnly}
    <div class="row">
      <span class="ic"><Icon name="focus" size={22} /></span>
      <div class="col">
        <div class="line" role="radiogroup" aria-label={t("event.timeIs")} aria-describedby={e.busy ? "ev-busy-hint" : undefined}>
          <button class={["option", { on: e.busy }]} role="radio" aria-checked={e.busy} onclick={() => (e.busy = true)}>{t("event.busy")}</button>
          <button class={["option", { on: !e.busy }]} role="radio" aria-checked={!e.busy} onclick={() => (e.busy = false)}>{t("event.free")}</button>
        </div>
        {#if e.busy}<span class="hint" id="ev-busy-hint">{t("event.busyHint")}</span>{/if}
      </div>
    </div>
    {/if}

    {#if !google && !guestOnly}
      <div class="row">
        <span class="ic"><Icon name="lock" size={22} /></span>
        <label class="switchrow">
          <span><strong>{t("event.fixed")}</strong><small>{t("event.fixedHint")}</small></span>
          <input type="checkbox" class="switch" bind:checked={e.fixed} />
        </label>
      </div>
    {/if}

    {#if !google && !guestOnly}
      <div class="row">
        <span class="ic"><Icon name={e.encrypt ? "hidden" : "eye"} size={22} /></span>
        <label class="switchrow">
          <span><strong>{t("event.encrypt")}</strong><small class={{ warn: !e.encrypt }} role={e.encrypt ? undefined : "alert"}>{t(e.encrypt ? "event.encryptHint" : "event.plainWarn")}</small></span>
          <input type="checkbox" class="switch" bind:checked={e.encrypt} />
        </label>
      </div>
    {/if}

    {#if !google && initial.conference}
      <EventDetails event={{ ...initial, location: "", notes: "", checklist: undefined }} onError={(m) => (error = m)} />
    {:else if google}
      <EventDetails event={{ ...initial, location: "" }} onError={(m) => (error = m)} />
    {/if}
  </div>
  {#if error}<div class="error" role="alert">{error}</div>{/if}
</Dialog>

<style>
  .rows,
  .col {
    display: flex;
    flex-direction: column;
    gap: 18px;
    min-width: 0;
  }
  .col {
    flex: 1;
    gap: 10px;
  }
  .row {
    display: flex;
    gap: 16px;
  }
  .ic {
    flex: none;
    width: 22px;
    padding-top: 8px;
    color: var(--text-soft);
  }
  .line {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .grow {
    flex: 1;
    min-width: 0;
    min-height: 44px;
  }
  textarea {
    width: 100%;
    resize: vertical;
    padding: 12px 14px;
  }
  .auto {
    display: flex;
    align-items: center;
    gap: 12px;
    min-height: 52px;
    padding: 8px 14px;
    border: 1px solid var(--line);
    border-radius: 14px;
    background: none;
    text-align: left;
  }
  .auto:hover {
    background: var(--bg-hover);
  }
  .auto span {
    flex: 1;
    min-width: 0;
  }
  .auto strong,
  .auto small {
    display: block;
  }
  .auto small {
    color: var(--text-soft);
    font-size: 13px;
  }
  .belongs {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 12px;
    padding: 10px 14px;
    border-radius: 14px;
    background: var(--accent-soft);
    color: var(--on-accent-soft);
  }
  .belongs span {
    flex: 1 1 200px;
  }
  .lbl {
    font-size: 13px;
    font-weight: 600;
    color: var(--text-soft);
  }
  .hint {
    color: var(--text-soft);
    font-size: 13px;
    line-height: 1.45;
    margin: 0;
  }
  .warn,
  small.warn {
    color: var(--danger);
    font-size: 13px;
  }
  .toggle {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    align-self: flex-start;
  }
  .switchrow {
    flex: 1;
    display: flex;
    align-items: center;
    gap: 16px;
  }
  .switchrow span {
    flex: 1;
  }
  .switchrow strong {
    display: block;
    font-weight: 600;
  }
  .switchrow small {
    font-size: 13px;
    color: var(--text-soft);
  }
  .dot {
    width: 12px;
    height: 12px;
    border-radius: 4px;
    background: var(--acc, var(--cal-0));
  }
  .option small {
    font-weight: 400;
  }
  .option.details {
    border-color: var(--danger);
  }
  .answer {
    display: flex;
    flex-direction: column;
    gap: 10px;
    background: var(--accent-soft);
    color: var(--on-accent-soft);
    border-radius: 18px;
    padding: 14px 18px;
  }
  .answer .option.on {
    background: var(--accent);
    color: var(--on-accent);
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
  .confirm.scope {
    background: var(--accent-soft);
    color: var(--on-accent-soft);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 8px;
  }
  .confirm .btn:not(.primary, .text) {
    color: var(--text);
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
  @media (max-width: 760px) {
    .option {
      min-height: 44px;
    }
    .row {
      gap: 12px;
    }
  }
</style>
