<script lang="ts">
  // A meeting that schedules itself (#277): who, how long, the best time and what else is
  // allowed. Saved only after the user has agreed to what provider and guests will see.
  import { onMount, untrack } from "svelte";
  import { accountLabel, accountStyle, accounts, accountWithProvider } from "./accounts.svelte";
  import { api, parseDay, type Meeting } from "./api";
  import { fmtDayMonth, fmtTime } from "./dates";
  import Dialog from "./Dialog.svelte";
  import { t, tn } from "./i18n/index.svelte";
  import { endShown, endStored, sameHours, toggleDay } from "./meetings";
  import PeoplePicker from "./PeoplePicker.svelte";
  import { weekdayName } from "./rrule";

  let {
    item,
    onSaved,
    onEnd,
    onFreeBusy,
    onClose,
  }: {
    item: Meeting;
    onSaved: () => Promise<void>;
    onEnd: (item: Meeting) => void;
    /** Turns looking up when guests are free on or off for the calendar. */
    onFreeBusy: (account: string, on: boolean) => Promise<void>;
    onClose: () => void;
  } = $props();

  const initial = untrack(() => item);
  /** Groups send no invitations. */
  const calendars = $derived(accounts.list.filter((a) => !a.group));
  let m = $state<Meeting>({
    ...structuredClone(untrack(() => $state.snapshot(item) as Meeting)),
    account: untrack(() => (calendars.some((a) => a.account === item.account) ? item.account : (calendars[0]?.account ?? item.account))),
  });
  /** Hours for each day of its own. */
  let perDay = $state(initial.allowed.length > 1 && !sameHours(initial.allowed));
  let confirming = $state(false);
  /** What the changes here are measured against: another device may have changed the rule since. */
  let shown: Meeting | null = initial.uid ? (untrack(() => $state.snapshot(item)) as Meeting) : null;
  let busy = $state(false);
  let error = $state("");
  let titleInput: HTMLInputElement;
  onMount(() => titleInput.focus());

  const DAYS = [0, 1, 2, 3, 4, 5, 6];
  const shared = $derived(sameHours(m.allowed) ?? { from: m.allowed[0]?.from ?? "09:00", to: m.allowed[0]?.to ?? "17:00" });
  const attendees = $derived(m.guests.map((g) => ({ address: `mailto:${g.address}`, name: g.name, status: "", resource: false, optional: g.optional })));
  const chosen = $derived(accounts.list.find((a) => a.account === m.account));
  const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  const priorities = [
    { v: 1, label: "task.p1" },
    { v: 3, label: "task.p2" },
    { v: 5, label: "task.p3" },
    { v: 7, label: "task.p4" },
  ] as const;
  const weeks = $derived(initial.weeks ?? []);
  const ready = $derived(!!m.title.trim() && m.guests.some((g) => !g.optional) && m.allowed.length > 0);

  function setShared(part: "from" | "to", value: string) {
    if (!value) return;
    m.allowed = m.allowed.map((h) => ({ ...h, [part]: part === "to" ? endStored(value) : value }));
  }
  function setDay(day: number, part: "from" | "to", value: string) {
    if (!value) return;
    m.allowed = m.allowed.map((h) => (h.day === day ? { ...h, [part]: part === "to" ? endStored(value) : value } : h));
  }
  function oneRange(on: boolean) {
    perDay = !on;
    if (on) m.allowed = m.allowed.map((h) => ({ ...h, ...shared }));
  }

  async function save(confirm = false) {
    if (!ready || busy) return;
    busy = true;
    error = "";
    try {
      // Whether somebody would see something new is for the backend to say.
      const done = await api.saveMeeting($state.snapshot(m) as Meeting, shown, confirm);
      if ("confirm" in done) {
        // With what other devices changed meanwhile: that is what the question is about.
        m = done.confirm.item;
        shown = done.confirm.shown;
        confirming = true;
        return;
      }
      await onSaved();
      onClose();
    } catch (e) {
      error = String(e);
      confirming = false;
    } finally {
      busy = false;
    }
  }

  async function freeBusy(on: boolean) {
    busy = true;
    try {
      await onFreeBusy(m.account, on);
    } finally {
      busy = false;
    }
  }
</script>

{#snippet footer()}
  {#if confirming}
    <div class="confirm" role="alertdialog" aria-label={t("meeting.confirmLabel")}>
      <strong>{t("meeting.confirmTitle")}</strong>
      <span>{t("meeting.confirmSee", { calendar: accountWithProvider(m.account), title: m.title.trim(), guests: m.guests.map((g) => (g.name ? `${g.name} <${g.address}>` : g.address)).join(", ") })}</span>
      <span>{t("meeting.confirmMail")}</span>
      <div class="actions">
        <button class="btn" onclick={() => (confirming = false)}>{t("common.cancel")}</button>
        <button class="btn primary danger" onclick={() => save(true)} disabled={busy}>{t("meeting.confirmYes")}</button>
      </div>
    </div>
  {:else}
    {#if initial.uid}<button class="btn text danger" onclick={() => onEnd(initial)} disabled={busy}>{t("meeting.end")}</button>{/if}
    <span class="spacer"></span>
    <button class="btn text" onclick={onClose}>{t("common.cancel")}</button>
    <button class="btn primary" onclick={() => save()} disabled={busy || !ready}>{t("common.save")}</button>
  {/if}
{/snippet}

<Dialog label={t("meeting.title")} title={t("meeting.title")} width={640} full {onClose} onSubmit={() => !confirming && save()} {footer}>
  <p class="hint">{t("meeting.intro")}</p>
  <!-- What is being agreed to must not change under the question. -->
  <fieldset class="rows" disabled={confirming}>
    <input class="headline" placeholder={t("event.titlePlaceholder")} aria-label={t("event.title")} bind:value={m.title} bind:this={titleInput} />

    {#if initial.uid && initial.confirmed && !initial.sends}
      <div class="wait" role="status">
        <span>{t("meeting.elsewhere")}</span>
        <button type="button" class="btn small" onclick={() => (confirming = true)} disabled={!ready}>{t("meeting.sendHere")}</button>
      </div>
    {/if}

    {#if weeks.length}
      <section>
        <h3>{t("meeting.next")}</h3>
        <ul class="weeks">
          {#each weeks as w (w.event)}
            <li>{#if w.start}{fmtDayMonth(new Date(w.start))}, {fmtTime(new Date(w.start))}{:else}{t("meeting.weekOf", { day: fmtDayMonth(parseDay(w.monday)) })}: {t(`meeting.why.${w.skipped ?? "no_slot"}`)}{/if}</li>
          {/each}
        </ul>
      </section>
    {/if}

    <section>
      <h3 id="meet-guests">{t("event.guests")}</h3>
      <PeoplePicker
        guests={attendees}
        onChange={(next) => (m.guests = next.map((a) => ({ address: a.address.replace(/^mailto:/i, ""), name: a.name, optional: a.optional })))}
        labelledby="meet-guests"
      />
      {#if m.guests.length > 1}
        {#each m.guests as g, i (g.address)}
          <label class="check"><input type="checkbox" checked={g.optional} onchange={(ev) => (m.guests[i].optional = ev.currentTarget.checked)} /> {t("meeting.optional", { name: g.name || g.address })}</label>
        {/each}
      {/if}
      {#if m.guests.length && m.guests.every((g) => g.optional)}<span class="warn" role="alert">{t("meeting.needOne")}</span>{/if}
    </section>

    <section>
      <h3 id="meet-cal">{t("meeting.from")}</h3>
      <div class="line" role="radiogroup" aria-labelledby="meet-cal">
        {#each calendars as a (a.account)}
          <button type="button" class={["option", { on: m.account === a.account }]} role="radio" aria-checked={m.account === a.account} onclick={() => (m.account = a.account)}><i class="dot" style={accountStyle(a.account)} aria-hidden="true"></i>{accountLabel(a.account)}</button>
        {/each}
      </div>
    </section>

    <section>
      <h3 id="meet-length">{t("meeting.length")}</h3>
      <div class="line" role="radiogroup" aria-labelledby="meet-length">
        {#each [15, 30, 45, 60] as n (n)}
          <button type="button" class={["option", { on: m.minutes === n }]} role="radio" aria-checked={m.minutes === n} onclick={() => (m.minutes = n)}>{t("meeting.minutes", { n })}</button>
        {/each}
        <label class="inline"><input type="number" min="5" max="720" step="5" bind:value={m.minutes} aria-label={t("meeting.lengthOther")} /> min</label>
      </div>
    </section>

    <section>
      <h3 id="meet-every">{t("meeting.every")}</h3>
      <div class="line" role="radiogroup" aria-labelledby="meet-every">
        {#each [1, 2, 4] as n (n)}
          <button type="button" class={["option", { on: m.every === n }]} role="radio" aria-checked={m.every === n} onclick={() => (m.every = n)}>{tn("meeting.weeks", n)}</button>
        {/each}
      </div>
      <label class="inline">{t("meeting.first")} <input type="date" bind:value={() => m.first, (v) => v && (m.first = v)} /></label>
    </section>

    <section>
      <h3 id="meet-best">{t("meeting.best")}</h3>
      <div class="days" role="radiogroup" aria-labelledby="meet-best">
        {#each DAYS as d (d)}
          <button type="button" class={["option", { on: m.best_day === d }]} role="radio" aria-checked={m.best_day === d} aria-label={weekdayName(d)} onclick={() => (m.best_day = d)}>{weekdayName(d, "short").replace(".", "").slice(0, 2)}</button>
        {/each}
      </div>
      <input type="time" class="time" aria-label={t("meeting.bestAt")} bind:value={() => m.best_at, (v) => v && (m.best_at = v)} />
    </section>

    <section>
      <h3 id="meet-allowed">{t("meeting.allowed")}</h3>
      <div class="days" role="group" aria-labelledby="meet-allowed">
        {#each DAYS as d (d)}
          {const on = $derived(m.allowed.some((h) => h.day === d))}
          <button type="button" class={["option", { on }]} aria-pressed={on} aria-label={weekdayName(d)} onclick={() => (m.allowed = toggleDay(m.allowed, d))}>{weekdayName(d, "short").replace(".", "").slice(0, 2)}</button>
        {/each}
      </div>
      {#if m.allowed.length && perDay}
        {#each m.allowed as h (h.day)}
          <div class="range">
            <span class="day">{weekdayName(h.day)}</span>
            <input type="time" aria-label={`${weekdayName(h.day)}: ${t("meeting.fromTime")}`} value={h.from} onchange={(ev) => setDay(h.day, "from", ev.currentTarget.value)} />
            <span>{t("task.to")}</span>
            <input type="time" aria-label={`${weekdayName(h.day)}: ${t("meeting.toTime")}`} value={endShown(h.to)} onchange={(ev) => setDay(h.day, "to", ev.currentTarget.value)} />
          </div>
        {/each}
      {:else if m.allowed.length}
        <div class="range">
          <input type="time" aria-label={t("meeting.fromTime")} value={shared.from} onchange={(ev) => setShared("from", ev.currentTarget.value)} />
          <span>{t("task.to")}</span>
          <input type="time" aria-label={t("meeting.toTime")} value={endShown(shared.to)} onchange={(ev) => setShared("to", ev.currentTarget.value)} />
        </div>
      {:else}
        <span class="warn" role="alert">{t("meeting.needDay")}</span>
      {/if}
      {#if m.allowed.length > 1}
        <label class="check"><input type="checkbox" checked={perDay} onchange={(ev) => oneRange(!ev.currentTarget.checked)} /> {t("meeting.perDay")}</label>
      {/if}
      {#if m.timezone !== zone}<span class="hint">{t("meeting.zone", { zone: m.timezone })}</span>{/if}
    </section>

    <section>
      <h3 id="meet-prio">{t("task.priority")}</h3>
      <div class="line" role="radiogroup" aria-labelledby="meet-prio" aria-describedby="meet-prio-hint">
        {#each priorities as p (p.v)}
          <button type="button" class={["option", { on: m.priority === p.v }]} role="radio" aria-checked={m.priority === p.v} onclick={() => (m.priority = p.v)}>{t(p.label)}</button>
        {/each}
      </div>
      <span class="hint" id="meet-prio-hint">{t("meeting.priorityHint")}</span>
    </section>

    {#if chosen?.email}
      <label class="switchrow">
        <span><strong>{t("meeting.freeBusy")}</strong><small>{t(chosen.provider === "outlook" ? "meeting.freeBusyOutlook" : "meeting.freeBusyGoogle")}</small></span>
        <input type="checkbox" class="switch" checked={!!chosen.free_busy} disabled={busy} onchange={(ev) => { const on = ev.currentTarget.checked; ev.currentTarget.checked = !!chosen.free_busy; void freeBusy(on); }} />
      </label>
    {/if}
    {#if initial.uid}
      <label class="switchrow">
        <span><strong>{t("meeting.pause")}</strong><small>{t("meeting.pauseHint")}</small></span>
        <input type="checkbox" class="switch" bind:checked={m.paused} />
      </label>
    {/if}
    <p class="hint">{t("meeting.rules")}</p>
  </fieldset>
  {#if error}<div class="error" role="alert">{error}</div>{/if}
</Dialog>

<style>
  .rows {
    display: flex;
    flex-direction: column;
    gap: 20px;
    min-width: 0;
    margin: 0;
    padding: 0;
    border: 0;
  }
  section {
    display: flex;
    flex-direction: column;
    gap: 10px;
    min-width: 0;
  }
  h3 {
    margin: 0;
    font-size: 13px;
    font-weight: 600;
    color: var(--text-soft);
  }
  .line {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }
  .days {
    display: flex;
    gap: 6px;
    max-width: 440px;
  }
  .days .option {
    flex: 1;
    min-width: 0;
    min-height: 44px;
    padding: 0;
  }
  .range {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px;
  }
  .day {
    width: 96px;
  }
  .time {
    align-self: flex-start;
  }
  .inline,
  .check {
    display: inline-flex;
    align-items: center;
    align-self: flex-start;
    gap: 8px;
  }
  .inline input[type="number"] {
    width: 80px;
  }
  .dot {
    width: 12px;
    height: 12px;
    border-radius: 4px;
    background: var(--acc, var(--cal-0));
  }
  .weeks {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .weeks li {
    padding: 4px 0;
  }
  .hint {
    margin: 0;
    color: var(--text-soft);
    font-size: 13px;
    line-height: 1.45;
  }
  .warn {
    color: var(--danger);
    font-size: 13px;
  }
  .wait {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 12px;
    padding: 12px 16px;
    border-radius: 18px;
    background: var(--accent-soft);
    color: var(--on-accent-soft);
  }
  .wait span {
    flex: 1 1 260px;
  }
  .switchrow {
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
  .confirm {
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 14px 18px;
    border-radius: 18px;
    background: var(--danger-soft);
    color: var(--danger);
    overflow-wrap: anywhere;
  }
  .confirm .btn:not(.primary) {
    color: var(--text);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 8px;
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
    .day {
      flex-basis: 100%;
      margin-bottom: -6px;
    }
    .option,
    .check,
    input[type="time"],
    input[type="date"] {
      min-height: 44px;
    }
  }
</style>
