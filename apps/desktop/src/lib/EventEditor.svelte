<script lang="ts">
  import { t, tn } from "./i18n/index.svelte";
  import { onMount, untrack } from "svelte";
  import { api, type EventDto } from "./api";
  import { accountLabel, accountStyle, accounts } from "./accounts.svelte";
  import EventDetails from "./EventDetails.svelte";
  import NativeRemove from "./NativeRemove.svelte";
  import {
    build,
    defaultForm,
    matchSuggestion,
    monthlyLabel,
    parse as parseRule,
    suggestions,
    weekOfMonth,
    weekdayName,
    type Freq,
    type RuleForm,
  } from "./rrule";
  import { fromDateInput, fromLocalInput, toDateInput, toLocalInput } from "./dates";
  import Checklist from "./Checklist.svelte";
  import { cycleAlso, newInvitation, newPlaintextTargets, normalizeAlso } from "./also";
  import type { InviteMode } from "./api";
  import PeoplePicker from "./PeoplePicker.svelte";

  let {
    event,
    onSave,
    onDelete,
    onClose,
  }: {
    event: EventDto;
    /** `onlyThis`: opened at one occurrence of a series, change just that one. */
    onSave: (e: EventDto, allowPlaintext: boolean, onlyThis: boolean) => Promise<void>;
    onDelete: (event: EventDto, onlyThis: boolean) => Promise<void>;
    onClose: () => void;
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
  let start = $state(toLocalInput(initial.start));
  let end = $state(toLocalInput(initial.end));
  let allDay = $state(initial.all_day);
  // Whole days: first and last day (inclusive; stored with an exclusive end).
  let firstDay = $state(toDateInput(new Date(initial.start)));
  let lastDay = $state(toDateInput(new Date(new Date(initial.end).getTime() - 1)));

  function toggleAllDay() {
    allDay = !allDay;
    if (allDay) {
      firstDay = start.slice(0, 10);
      lastDay = end.slice(0, 10) < firstDay ? firstDay : end.slice(0, 10);
    } else {
      start = `${firstDay}T09:00`;
      end = `${firstDay}T10:00`;
    }
  }
  let busy = $state(false);
  let error = $state("");
  let confirmPlain = $state(false);
  /** Calendars that would get plaintext for the first time, named in the confirmation. */
  let plainTargets = $state<string[]>([]);
  /** "Work (Google), ACME (Outlook)": who reads the plaintext. */
  const targetNames = $derived(
    plainTargets
      .map((a) => {
        const p = accounts.list.find((x) => x.account === a)?.provider;
        return p ? `${accountLabel(a)} (${t(p === "outlook" ? "side.outlook" : "side.google")})` : accountLabel(a);
      })
      .join(", "),
  );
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
  let scopeAsk = $state<"save" | "delete" | null>(null);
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
  /** A group event someone else hosts: shown, answered, not changed. */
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
  const FREQS: Freq[] = ["DAILY", "WEEKLY", "MONTHLY", "YEARLY"];
  const startDate = $derived(allDay ? fromDateInput(firstDay) : new Date(start || initial.start));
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

  function toggleDay(d: number) {
    custom.byDay = custom.byDay.includes(d) ? custom.byDay.filter((x) => x !== d) : [...custom.byDay, d];
  }

  // Moving the start keeps the duration, like in Google Calendar.
  let lastStart = untrack(() => start);
  $effect(() => {
    if (start && lastStart && start !== lastStart) {
      const shift = new Date(start).getTime() - new Date(lastStart).getTime();
      if (end) end = toLocalInput(new Date(new Date(end).getTime() + shift).toISOString());
    }
    lastStart = start;
  });

  async function save() {
    error = "";
    let out: EventDto;
    if (allDay) {
      const s = fromDateInput(firstDay);
      const last = fromDateInput(lastDay);
      const after = new Date(last.getFullYear(), last.getMonth(), last.getDate() + 1);
      out = { ...e, all_day: true, start: s.toISOString(), end: after.toISOString() };
    } else {
      out = { ...e, all_day: false, start: fromLocalInput(start) ?? "", end: fromLocalInput(end) ?? "" };
    }
    out.repeat = currentRule();
    // A group event reaches every member, so it has no further calendars of one of them.
    out.also = google || inGroup ? [] : normalizeAlso(e.also, out.account);
    // Without guests (or for a series) there is nobody to send an invitation to.
    // In a group, guests are invited encrypted (no native invitation).
    if (!out.attendees?.length || out.repeat || inGroup) out.invite = "private";
    // A changed repetition always concerns the whole series.
    if (isOccurrence && onlyThis === null && out.repeat === initial.repeat) {
      scopeAsk = "save";
      return;
    }
    // Plaintext for a calendar that had none from this event: confirm, naming who reads it.
    const newTargets = google ? [] : newPlaintextTargets(isNew ? null : initial, out);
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

  function onKey(ev: KeyboardEvent) {
    if (ev.key === "Escape") onClose();
    if (ev.key === "Enter" && (ev.metaKey || ev.ctrlKey)) save();
  }
</script>

<svelte:window onkeydown={onKey} />

<div class="backdrop" role="presentation" onclick={onClose}></div>
<div class="dialog" role="dialog" aria-modal="true" aria-label={google ? t("event.googleTitle") : isNew ? t("event.new") : t("event.edit")}>
  {#if google}<p class="hint">{t("event.fromGoogle")}</p>{/if}
  {#if guestOnly}
    <div class="answer" role="group" aria-label={t("event.answer")}>
      <span>{t("event.guestOnly")}</span>
      <div class="seg" role="radiogroup" aria-label={t("event.answer")}>
        {#each [["ACCEPTED", "event.answerYes"], ["TENTATIVE", "event.answerMaybe"], ["DECLINED", "event.answerNo"]] as [st, key] (st)}
          <button role="radio" aria-checked={answer === st} class:on={answer === st} onclick={() => reply(st as "ACCEPTED")}>{t(key as "event.answerYes")}</button>
        {/each}
      </div>
    </div>
  {/if}
  <input class="title" placeholder={t("event.titlePlaceholder")} aria-label={t("event.title")} bind:value={e.title} bind:this={titleInput} />

  <div class="rows">
    <span class="lbl" id="ev-allday">{t("event.duration")}</span>
    <label class="toggle"><input type="checkbox" checked={allDay} onchange={toggleAllDay} aria-describedby="ev-allday" /> {t("event.allDay")}</label>

    {#if allDay}
      <label class="lbl" for="ev-first">{t("event.from")}</label>
      <input id="ev-first" type="date" bind:value={firstDay} />

      <label class="lbl" for="ev-last">{t("event.until")}</label>
      <input id="ev-last" type="date" bind:value={lastDay} min={firstDay} />
    {:else}
      <label class="lbl" for="ev-start">{t("event.start")}</label>
      <input id="ev-start" type="datetime-local" bind:value={start} />

      <label class="lbl" for="ev-end">{t("event.end")}</label>
      <input id="ev-end" type="datetime-local" bind:value={end} />
    {/if}

    {#if !google}
    <label class="lbl" for="ev-repeat">{t("event.repeat")}</label>
    <select id="ev-repeat" bind:value={repeatId}>
      <option value="none">{t("rrule.none")}</option>
      {#each options as o (o.id)}<option value={o.id}>{o.label}</option>{/each}
      <option value="custom">{t("rrule.custom")}</option>
    </select>

    {#if repeatId === "custom"}
      <span></span>
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
      <fieldset class="custom" oninput={() => (customTouched = true)} onclick={() => (customTouched = true)}>
        <legend class="sr-only">{t("rrule.custom")}</legend>
        {#if raw && !customTouched}<p class="hint">{raw}</p>{/if}
        <div class="inline">
          <span>{t("rrule.every")}</span>
          <input class="num" type="number" min="1" max="99" bind:value={custom.interval} aria-label={t("rrule.interval")} />
          <select bind:value={custom.freq} aria-label={t("rrule.unit")}>
            {#each FREQS as f (f)}<option value={f}>{tn(`rrule.unit.${f}`, custom.interval)}</option>{/each}
          </select>
        </div>
        {#if custom.freq === "WEEKLY"}
          <div class="inline" role="group" aria-label={t("rrule.repeatOn")}>
            <span>{t("rrule.repeatOn")}</span>
            {#each [0, 1, 2, 3, 4, 5, 6] as d (d)}
              <button
                type="button"
                class="day"
                class:on={custom.byDay.includes(d)}
                aria-pressed={custom.byDay.includes(d)}
                aria-label={weekdayName(d)}
                onclick={() => toggleDay(d)}
              >{weekdayName(d, "narrow")}</button>
            {/each}
          </div>
        {/if}
        {#if custom.freq === "MONTHLY"}
          <select bind:value={custom.monthly} aria-label={t("rrule.monthlyKind")}>
            <option value="day">{monthlyLabel("day", startDate)}</option>
            {#if weekOfMonth(startDate).nth <= 4}<option value="nth">{monthlyLabel("nth", startDate)}</option>{/if}
            {#if weekOfMonth(startDate).last}<option value="last">{monthlyLabel("last", startDate)}</option>{/if}
          </select>
        {/if}
        <div class="ends" role="radiogroup" aria-label={t("rrule.ends")}>
          <span>{t("rrule.ends")}</span>
          <label><input type="radio" bind:group={custom.end} value="never" /> {t("rrule.never")}</label>
          <label>
            <input type="radio" bind:group={custom.end} value="until" />
            {t("rrule.onDate")}
            <input type="date" bind:value={custom.until} disabled={custom.end !== "until"} aria-label={t("rrule.endDate")} />
          </label>
          <label>
            <input type="radio" bind:group={custom.end} value="count" />
            {t("rrule.after")}
            <input class="num" type="number" min="1" max="999" bind:value={custom.count} disabled={custom.end !== "count"} aria-label={t("rrule.count")} />
            {tn("rrule.occurrences", custom.count)}
          </label>
        </div>
      </fieldset>
    {/if}
    {/if}

    <span class="lbl" id="ev-busy">{t("event.timeIs")}</span>
    <div class="seg" role="radiogroup" aria-labelledby="ev-busy" aria-describedby={e.busy ? "ev-busy-hint" : undefined}>
      <button role="radio" aria-checked={e.busy} class:on={e.busy} onclick={() => (e.busy = true)}>{t("event.busy")}</button>
      <button role="radio" aria-checked={!e.busy} class:on={!e.busy} onclick={() => (e.busy = false)}>{t("event.free")}</button>
    </div>
    {#if e.busy}
      <span></span><span class="hint" id="ev-busy-hint">{t("event.busyHint")}</span>
    {/if}

    {#if !google}
    <span class="lbl" id="ev-account">{t("event.calendar")}</span>
    <div class="seg" role="radiogroup" aria-labelledby="ev-account">
      {#each accounts.list as a (a.account)}
        <button role="radio" aria-checked={e.account === a.account} class:on={e.account === a.account} onclick={() => (e.account = a.account)}><i class="dot" style={accountStyle(a.account)} aria-hidden="true"></i>{accountLabel(a.account)}</button>
      {/each}
    </div>

    {#if others.length && !inGroup}
      <span class="lbl" id="ev-also">{t("event.also")}</span>
      <div class="also">
        <div class="inline" role="group" aria-labelledby="ev-also" aria-describedby="ev-also-hint">
          {#each others as a (a.account)}
            {@const st = alsoState(a.account)}
            <button
              type="button"
              class="chip"
              class:on={st !== "off"}
              class:details={st === "details"}
              aria-pressed={st !== "off"}
              aria-label={`${accountLabel(a.account)}: ${t(`event.also.${st}`)}`}
              onclick={() => (e.also = cycleAlso(e.also, a.account))}
            ><i class="dot" style={accountStyle(a.account)} aria-hidden="true"></i>{accountLabel(a.account)}{#if st !== "off"}<small>{t(`event.also.${st}`)}</small>{/if}</button>
          {/each}
        </div>
        <span class="hint" id="ev-also-hint">{t("event.alsoHint")}</span>
        {#if e.also.some((x) => x.details && x.account !== e.account)}<span class="warn" role="alert">{t("event.alsoWarn")}</span>{/if}
      </div>
    {/if}
    {/if}

    {#if !google}
      <span class="lbl" id="ev-guests">{t("event.guests")}</span>
      <div class="guests">
        <PeoplePicker guests={e.attendees} onChange={(next) => (e.attendees = next)} labelledby="ev-guests" />
        {#if e.attendees.length && e.invite === "private"}<span class="hint">{t("event.guestsHint")}</span>{/if}
      </div>
      {#if e.attendees.length && inGroup}
        <span></span><span class="hint">{t("event.inviteGroup")}</span>
      {:else if inGroup && initial.hosted && !guestOnly}
        <span></span>
        <div class="guests">
          <label class="toggle"><input type="checkbox" bind:checked={e.whole_group} aria-describedby="ev-whole-hint" /> {t("event.wholeGroup")}</label>
          <span class="hint" id="ev-whole-hint">{t(e.whole_group ? "event.wholeGroupOn" : "event.wholeGroupOff")}</span>
        </div>
      {:else if e.attendees.length}
        <span class="lbl" id="ev-invite">{t("event.invite")}</span>
        <div class="guests">
          <div class="seg" role="radiogroup" aria-labelledby="ev-invite" aria-describedby="ev-invite-hint">
            {#each MODES as m (m)}
              <button
                role="radio"
                aria-checked={e.invite === m}
                class:on={e.invite === m}
                disabled={m !== "private" && repeatId !== "none"}
                onclick={() => (e.invite = m)}
              >{t(`event.invite.${m}`)}</button>
            {/each}
          </div>
          <span class="hint" id="ev-invite-hint">{repeatId !== "none" ? t("event.inviteRecurring") : t(`event.invite.${e.invite}Hint`)}</span>
        </div>
      {/if}
    {/if}

    <label class="lbl" for="ev-location">{t("event.location")}</label>
    <input id="ev-location" bind:value={e.location} />

    {#if !google}
    {#if !isNew && (checklist.lines.length || checklist.error)}
      <span class="lbl">{t("task.checklist")}</span>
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

    <label class="lbl" for="ev-notes">{t("event.notes")}</label>
    <div class="notes">
      <textarea id="ev-notes" rows="3" bind:value={e.notes}></textarea>
      <span class="hint">{t("event.notesHint")}</span>
    </div>

    <span class="lbl" id="ev-google">{t("event.atGoogle")}</span>
    <div class="inline">
      <label class="toggle"><input type="checkbox" bind:checked={e.encrypt} aria-describedby="ev-google" /> {e.encrypt ? t("common.encrypted") : t("common.plaintext")}</label>
      {#if !e.encrypt}<span class="warn" role="alert">{t("event.plainWarn")}</span>{/if}
    </div>
    {/if}
  </div>

  {#if !google && initial.conference}
    <EventDetails event={{ ...initial, location: "", notes: "", checklist: undefined }} onError={(m) => (error = m)} />
  {:else if google}
    <EventDetails event={{ ...initial, location: "" }} onError={(m) => (error = m)} />
  {/if}

  {#if confirmPlain}
    <div class="confirm" role="alertdialog" aria-label={t("event.confirmLabel")}>
      <strong>{t("event.plainConfirm")}</strong>
      {#if confirmInvite}{t(`event.inviteConfirm.${confirmInvite}`, { n: e.attendees.length })}{/if}
      {t("event.plainConfirmTargets", { calendars: targetNames })}
      <div class="actions">
        <button class="btn" onclick={() => (confirmPlain = false)}>{t("common.cancel")}</button>
        <button class="btn primary danger-bg" onclick={save} disabled={busy}>{t("common.yesPlaintext")}</button>
      </div>
    </div>
  {/if}
  {#if scopeAsk}
    <div class="confirm scope" role="alertdialog" aria-label={t("event.scopeLabel")}>
      <strong>{t(scopeAsk === "save" ? "event.scopeSave" : "event.scopeDelete")}</strong>
      <div class="actions">
        <button class="btn" onclick={() => (scopeAsk = null)}>{t("common.cancel")}</button>
        <span class="spacer"></span>
        <button class="btn" onclick={() => chooseScope(false)} disabled={busy}>{t("event.scopeAll")}</button>
        <button class="btn primary" onclick={() => chooseScope(true)} disabled={busy}>{t("event.scopeThis")}</button>
      </div>
    </div>
  {/if}
  {#if error}<div class="error" role="alert">{error}</div>{/if}

  <div class="actions">
    {#if !isNew && !google && !guestOnly}<button class="btn danger" onclick={remove} disabled={busy}>{t("common.delete")}</button>{/if}
    {#if google}<NativeRemove event={initial} {busy} onRemove={remove} />{/if}
    <span class="spacer"></span>
    <button class="btn" onclick={onClose}>{t("common.cancel")}</button>
    <button class="btn primary" onclick={save} disabled={busy || !e.title.trim() || guestOnly}>{t("common.save")}</button>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: var(--scrim);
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
    border-radius: 28px;
    box-shadow: var(--shadow);
    padding: 24px 28px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }
  .title {
    font-size: 24px;
    font-weight: 600;
    letter-spacing: -0.3px;
    background: none;
    border: 0;
    border-bottom: 2px solid var(--line);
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
  .lbl {
    color: var(--text-soft);
    font-size: 13px;
  }
  .hint {
    color: var(--text-soft);
    font-size: 12px;
    margin-top: -6px;
  }
  .inline {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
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
  .answer {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 12px;
    background: var(--accent-soft);
    border-radius: var(--radius);
    padding: 8px 12px;
    font-size: 13px;
  }
  .guests {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .guests .hint {
    margin-top: 0;
  }
  .also {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .also .hint {
    margin-top: 0;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    border: 1px solid var(--line);
    border-radius: 16px;
    background: transparent;
    padding: 4px 10px;
    font-size: 13px;
  }
  .chip.on {
    background: var(--accent-soft);
    font-weight: 600;
  }
  .chip.details {
    border-color: var(--danger);
  }
  .chip small {
    font-weight: 400;
    color: var(--text-soft);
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
  .custom {
    border: 1px solid var(--line);
    border-radius: var(--radius);
    margin: -4px 0 0;
    padding: 10px 12px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    font-size: 13px;
  }
  .num {
    width: 64px;
  }
  .day {
    width: 30px;
    height: 30px;
    border-radius: 50%;
    border: 1px solid var(--line);
    background: none;
    padding: 0;
    font-size: 12px;
  }
  .day.on {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--on-accent);
  }
  .ends {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .ends label {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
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
  .confirm.scope {
    background: var(--accent-soft);
    color: var(--text);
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
  .notes {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .notes .hint {
    color: var(--text-soft);
    font-size: 12px;
  }
</style>
