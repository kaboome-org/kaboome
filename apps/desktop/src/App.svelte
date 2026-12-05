<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { VIEWS, initialView, rememberView, type CalendarView } from "./lib/views";
  import { LOCALES, i18n, t, tn } from "./lib/i18n/index.svelte";
  import ChatPanel from "./lib/ChatPanel.svelte";
  import EventEditor from "./lib/EventEditor.svelte";
  import ReviewDrawer from "./lib/ReviewDrawer.svelte";
  import Setup from "./lib/Setup.svelte";
  import EventDetails from "./lib/EventDetails.svelte";
  import NativeRemove from "./lib/NativeRemove.svelte";
  // The one logo (brand/logo.svg); native icons and the website derive from it (brand/sync.sh).
  import logoUrl from "../../../brand/logo.svg";
  import TaskEditor from "./lib/TaskEditor.svelte";
  import Checklist from "./lib/Checklist.svelte";
  import Qr from "./lib/Qr.svelte";
  import { changes, onChange, synced } from "./lib/changes.svelte";
  import Cheer, { cheer, cheerLine } from "./lib/Cheer.svelte";
  import { accountLabel, accountStyle, accounts } from "./lib/accounts.svelte";
  import { api, emptyEvent, emptyTask, taskOf, type AccountName, type CalendarChoice, type Provider, type CalItem, type EventDto, type ReviewItem, type Status, type TaskDto } from "./lib/api";
  import { addDays, fmtDayMonth, fmtMinutes, fmtMonthRange, isoWeek, fmtRange, fmtTime, startOfDay, startOfWeek } from "./lib/dates";

  const AUTO_SYNC_MS = 10 * 60_000;

  let status = $state<Status | null>(null);
  /** The calendar layout (views/index.ts); chosen per device in the side menu. */
  const firstView = initialView();
  let view = $state<CalendarView>(firstView);
  /** First visible day. Swiping moves it day by day. */
  let start = $state(firstView.startFor(new Date()));
  let items = $state<CalItem[]>([]);
  let tasks = $state<TaskDto[]>([]);
  let reviewItems = $state<ReviewItem[]>([]);
  let showReview = $state(false);
  let editing = $state<TaskDto | null>(null);
  let editingEvent = $state<EventDto | null>(null);
  /** A Google event shown read-only (no right to change it). */
  let viewingEvent = $state<EventDto | null>(null);
  let highlight = $state<string | null>(null);
  let selected = $state<{ item: CalItem; x: number; y: number } | null>(null);
  let syncing = $state(false);
  let lastSync = $state<Date | null>(null);
  let toasts = $state<{ id: number; text: string; kind: "ok" | "error" | "info" }[]>([]);
  let hidden = $state<Record<string, boolean>>({});
  let showDone = $state(false);
  let showChat = $state(false);
  let hasEditor = $state(false);
  let editorHint = $state(false);
  let loggingIn = $state<AccountName | null>(null);
  /** Sign-in was asked for, but the app has no OAuth client for the provider yet. */
  let clientSetup = $state<{ account: AccountName; provider: Provider } | null>(null);
  const SETUP_DOCS: Record<Provider, string> = {
    google: "https://github.com/kaboome-org/kaboome/blob/main/docs/GOOGLE_SETUP.md",
    outlook: "https://github.com/kaboome-org/kaboome/blob/main/docs/OUTLOOK_SETUP.md",
  };
  let showSide = $state(false);
  let deviceCode = $state<string | null>(null);
  /** The account whose calendar is being chosen, with its calendars. */
  let picking = $state<{ account: AccountName; choices: CalendarChoice[] | null } | null>(null);
  /** Set up is shown until the user finishes it, even once the folder exists
   *  (the recovery code must not vanish on the next status poll). */
  let onboarding = $state(false);
  const HINT_KEY = "kaboome.editorHintSeen";

  /** The data range the view needs. */
  const range = $derived(view.range(start));
  const lastShown = $derived(addDays(start, view.days - 1));
  const weeks = $derived(
    isoWeek(start) === isoWeek(lastShown)
      ? t("side.week", { n: isoWeek(start) })
      : t("side.weeks", { from: isoWeek(start), to: isoWeek(lastShown) }),
  );
  const visible = $derived(items.filter((i) => !hidden[i.account]));
  const lateTasks = $derived(new Set(tasks.filter((t) => t.late).flatMap((t) => [t.uid, t.work_uid])));
  const openTasks = $derived(tasks.filter((t) => !t.done));
  const doneTasks = $derived(tasks.filter((t) => t.done));
  const pending = $derived(status?.pending ?? 0);
  /** Ticks while the app is open, for the running time in the task list. */
  let clock = $state(Date.now());
  const runningMin = (task: TaskDto) =>
    task.running_since ? Math.max(0, Math.floor((clock - Date.parse(task.running_since)) / 60_000)) : 0;

  let toastId = 0;
  function toast(text: string, kind: "ok" | "error" | "info" = "info") {
    const id = ++toastId;
    toasts = [...toasts, { id, text, kind }];
    setTimeout(() => (toasts = toasts.filter((t) => t.id !== id)), kind === "error" ? 9000 : 4500);
  }

  /** Answers to older requests are dropped (fast clicking on ‹ › overtakes them). */
  let loadSeq = 0;
  let itemsJson = "";
  let tasksJson = "";
  /** Only replaces what really changed, so the 15 s poll does not redraw the calendar. */
  function setItems(next: CalItem[]) {
    const json = JSON.stringify(next);
    if (json !== itemsJson) [itemsJson, items] = [json, next];
  }
  function setTasks(next: TaskDto[]) {
    const json = JSON.stringify(next);
    if (json !== tasksJson) [tasksJson, tasks] = [json, next];
  }

  async function refresh() {
    try {
      status = await api.status();
      accounts.set(status.accounts);
      if (!status.open && !status.exists) onboarding = true;
      if (!status.open || onboarding) return;
      const seq = ++loadSeq;
      const [from, to] = range;
      const [nextItems, nextTasks] = await Promise.all([api.calendar(from, to), api.tasks()]);
      if (seq === loadSeq) setItems(nextItems);
      setTasks(nextTasks);
      if (showReview || status.pending > 0) reviewItems = await api.review();
    } catch (e) {
      // "Sync is running" is expected while syncing.
      if (!syncing) toast(String(e), "error");
    }
  }

  /** Navigating only needs the entries of the new range. */
  async function loadRange() {
    if (!status?.open || onboarding) return refresh();
    const seq = ++loadSeq;
    const [from, to] = range;
    try {
      const next = await api.calendar(from, to);
      if (seq === loadSeq) setItems(next);
    } catch (e) {
      if (!syncing) toast(String(e), "error");
    }
  }

  // A burst of changes (e.g. declining several invitations) goes out in one
  // sync, a few seconds after the last of them.
  const SYNC_DEBOUNCE_MS = 4000;
  let syncTimer: ReturnType<typeof setTimeout> | undefined;
  function syncSoon() {
    clearTimeout(syncTimer);
    syncTimer = setTimeout(() => {
      if (syncing || changes.waiting > 0) syncSoon();
      else void sync(true);
    }, SYNC_DEBOUNCE_MS);
  }
  onChange(syncSoon);

  async function sync(auto = false) {
    if (syncing) return;
    clearTimeout(syncTimer);
    const taken = changes.changed;
    if (pending > 0) {
      if (!auto) {
        reviewItems = await api.review();
        showReview = true;
        toast(t("toast.reviewFirst"), "info");
      }
      return;
    }
    syncing = true;
    try {
      const r = await api.sync();
      synced(taken);
      lastSync = new Date();
      const parts = [
        r.received && t("toast.received", { n: r.received }),
        r.pushed && t("toast.pushed", { n: r.pushed }),
        r.merged && t("toast.merged", { n: r.merged }),
        r.calendar_written + r.calendar_removed && t("toast.calendarUpdated", { n: r.calendar_written + r.calendar_removed }),
      ].filter(Boolean);
      if (!auto || parts.length) toast(parts.length ? t("toast.synced", { parts: parts.join(", ") }) : t("toast.upToDate"), "ok");
      for (const s of r.skipped) toast(t("toast.notSent", { what: s }), "error");
      for (const [name, min] of r.at_risk) toast(t("toast.atRisk", { name, time: fmtMinutes(min) }), "error");
      // Expected for habits (a day without room just skips them): only on a manual sync.
      if (!auto) for (const [name, n] of r.no_room) toast(tn("toast.noRoom", n, { name, n }), "info");
    } catch (e) {
      toast(t("toast.syncFailed", { error: String(e) }), "error");
    } finally {
      syncing = false;
      await refresh();
      // Changes made while it ran go out with the next one.
      if (changes.changed > 0 && pending === 0) syncSoon();
    }
  }

  function goToday() {
    start = view.startFor(new Date());
  }

  /** Switching keeps today in view if it is visible, otherwise the first visible day. */
  function setView(v: CalendarView) {
    const today = startOfDay(new Date());
    const showsToday = today >= start && today <= lastShown;
    view = v;
    rememberView(v);
    start = v.startFor(showsToday ? today : start);
  }

  function move(dir: number) {
    start = addDays(start, dir * view.step);
  }

  function selectItem(item: CalItem, rect: DOMRect) {
    if (item.kind === "block" && item.task_uid) {
      const t = taskOf(tasks, item.task_uid);
      if (t) {
        editing = t;
        return;
      }
    }
    if (item.kind === "event") {
      api
        .getEvent(item.uid, item.recurring ? item.start : null)
        .then((ev) => {
          if (ev.origin === "local" || ev.editable) editingEvent = ev;
          else viewingEvent = ev;
        })
        .catch((e) => toast(String(e), "error"));
      return;
    }
    selected = { item, x: Math.min(rect.right + 8, window.innerWidth - 340), y: Math.min(rect.top, window.innerHeight - 220) };
  }

  /** A `kaboome://open/…` link from a Google Calendar entry. */
  async function openRef(reference: string) {
    try {
      const target = await api.resolveRef(reference);
      if (!target) {
        toast(t("toast.refNotFound"), "error");
        return;
      }
      start = view.startFor(new Date(target.start));
      highlight = target.task_uid ?? target.uid;
      setTimeout(() => (highlight = null), 4000);
      await refresh();
      if (target.kind === "block" && target.task_uid) {
        const t = taskOf(tasks, target.task_uid);
        if (t) editing = t;
      } else if (target.kind === "event") {
        const ev = await api.getEvent(target.uid);
        if (ev.origin === "local") editingEvent = ev;
      }
    } catch (e) {
      toast(String(e), "error");
    }
  }

  function newEvent(at?: Date, allDay = false, end?: Date) {
    const s = at ?? new Date(Math.ceil(Date.now() / 1_800_000) * 1_800_000);
    const ev = emptyEvent(s, allDay);
    if (end && !allDay) ev.end = end.toISOString();
    editingEvent = ev;
  }

  /** Drag and drop in a view. */
  async function reschedule(item: CalItem, s: Date, e: Date) {
    try {
      await api.reschedule(item.uid, s, e, item.recurring ? item.start : null);
      toast(t(item.kind === "block" ? "toast.blockMoved" : "toast.eventMoved"), "ok");
    } catch (err) {
      toast(String(err), "error");
    } finally {
      await refresh();
    }
  }

  async function saveEvent(e: EventDto, allowPlaintext: boolean, onlyThis = false) {
    await api.saveEvent(e, allowPlaintext, onlyThis);
    toast(t(e.uid ? "toast.eventSaved" : "toast.eventCreated"), "ok");
    await refresh();
  }

  /** Native events are removed at the provider right away (declined if they are an invitation). */
  async function deleteEvent(ev: EventDto, onlyThis = false) {
    await api.deleteEvent(ev.uid, onlyThis ? (ev.occurrence ?? null) : null);
    toast(t(ev.invited ? "toast.eventDeclined" : "toast.eventDeleted"), "ok");
    await refresh();
  }

  async function removeViewed() {
    const ev = viewingEvent;
    if (!ev) return;
    // Closes at once: the next invitation can be declined while this one still
    // waits for a running sync; the badge on Sync counts what is under way.
    viewingEvent = null;
    try {
      await deleteEvent(ev);
    } catch (e) {
      toast(String(e), "error");
    }
  }

  async function saveTask(task: TaskDto, allowPlaintext: boolean) {
    await api.saveTask(task, allowPlaintext);
    toast(t(task.uid ? "toast.taskSaved" : "toast.taskCreated"), "ok");
    await refresh();
  }

  async function deleteTask(uid: string) {
    await api.deleteTask(uid);
    toast(t("toast.taskDeleted"), "ok");
    await refresh();
  }

  // ---- Doing the work: start, pause, done --------------------------------------
  // Each one is a small moment: a burst of emoji where it happened and a line of
  // encouragement. The calendar then shows what really happened.

  async function startTask(task: { uid: string; title: string }, anchor?: DOMRect) {
    try {
      await api.startTask(task.uid);
      cheer("start", anchor);
      toast(t("toast.started", { title: task.title, cheer: t(cheerLine("start")) }), "ok");
    } catch (e) {
      toast(String(e), "error");
    } finally {
      await refresh();
    }
  }

  async function pauseTask(title: string) {
    try {
      const min = await api.stopTask();
      toast(min > 0 ? t("toast.paused", { time: fmtMinutes(min), title }) : t("toast.pausedShort"), "ok");
    } catch (e) {
      toast(String(e), "error");
    } finally {
      await refresh();
    }
  }

  /** `block`: the calendar block it was checked in (counts as worked up to now if under way). */
  async function finishTask(task: { uid: string; title: string }, anchor?: DOMRect, block: string | null = null) {
    try {
      const min = await api.finishTask(task.uid, block);
      cheer("done", anchor);
      const line = t(cheerLine("done"));
      toast(
        min > 0 ? t("toast.finishedWorked", { title: task.title, time: fmtMinutes(min), cheer: line }) : t("toast.finished", { title: task.title, cheer: line }),
        "ok",
      );
    } catch (e) {
      toast(String(e), "error");
    } finally {
      await refresh();
    }
  }

  async function toggleDone(task: TaskDto, anchor?: DOMRect) {
    if (!task.done) return finishTask({ uid: task.work_uid, title: task.title }, anchor);
    try {
      await api.setTaskDone(task.work_uid, false);
      await refresh();
    } catch (e) {
      toast(String(e), "error");
    }
  }

  /** ▶ / ⏸ on a block in the calendar. */
  function playBlock(item: CalItem, anchor: DOMRect) {
    if (!item.task_uid) return;
    if (item.status === "running") void pauseTask(item.title);
    else void startTask({ uid: item.task_uid, title: item.title }, anchor);
  }

  /** ✓ on an entry in the calendar. */
  async function checkItem(item: CalItem, at: Date, anchor: DOMRect) {
    if (item.kind === "block" && item.task_uid) {
      if (item.status !== "missed") return finishTask({ uid: item.task_uid, title: item.title }, anchor, item.uid);
      try {
        await api.confirmBlock(item.uid);
        cheer("done", anchor);
        toast(t("toast.confirmed"), "ok");
      } catch (e) {
        toast(String(e), "error");
      } finally {
        await refresh();
      }
      return;
    }
    try {
      await api.setEventDone(item.uid, at, !item.done);
      if (!item.done) {
        cheer("done", anchor);
        toast(t("toast.checked", { title: item.title, cheer: t(cheerLine("done")) }), "ok");
      }
    } catch (e) {
      toast(String(e), "error");
    } finally {
      await refresh();
    }
  }

  async function openReview() {
    reviewItems = await api.review();
    showReview = true;
  }

  async function openEditor(skipHint = false) {
    let seen = false;
    try {
      seen = localStorage.getItem(HINT_KEY) === "1";
    } catch {
      /* no storage: show the hint every time */
    }
    if (!seen && !skipHint) {
      editorHint = true;
      return;
    }
    editorHint = false;
    try {
      await api.openInEditor();
      toast(t("toast.vscodeOpened"), "info");
    } catch (e) {
      toast(String(e), "error");
    }
  }

  async function login(account: AccountName) {
    const provider = status?.accounts.find((a) => a.account === account)?.provider;
    if (provider && status && !status.clients[provider]) {
      clientSetup = { account, provider };
      return;
    }
    loggingIn = account;
    toast(t("toast.browserOpens"), "info");
    try {
      const email = await api.login(account);
      toast(t("toast.signedIn", { email }), "ok");
      await refresh();
      await sync(true);
    } catch (e) {
      toast(t("toast.signInFailed", { error: String(e) }), "error");
    } finally {
      loggingIn = null;
    }
  }

  async function importClientFile(e: Event) {
    const input = e.target as HTMLInputElement;
    const file = input.files?.[0];
    input.value = "";
    if (!file || !clientSetup) return;
    const { account, provider } = clientSetup;
    try {
      await api.importClient(provider, await file.text());
      clientSetup = null;
      await refresh();
      await login(account);
    } catch (err) {
      toast(t("clientSetup.invalid", { error: String(err) }), "error");
    }
  }

  async function logout(account: AccountName) {
    try {
      const warning = await api.logout(account);
      toast(t("toast.signedOut", { account: accountName(account) }), "ok");
      if (warning) toast(t("toast.cleanupFailed", { error: warning }), "error");
      await refresh();
    } catch (e) {
      toast(String(e), "error");
    }
  }

  async function pickCalendar(account: AccountName) {
    if (picking?.account === account) {
      picking = null;
      return;
    }
    picking = { account, choices: null };
    try {
      const choices = await api.calendars(account);
      if (picking?.account === account) picking = { account, choices };
    } catch (e) {
      picking = null;
      toast(String(e), "error");
    }
  }

  async function chooseCalendar(account: AccountName, choice: CalendarChoice) {
    picking = null;
    try {
      await api.setCalendar(account, choice);
      toast(t("toast.calendarChosen", { account: accountName(account), calendar: choice.name }), "ok");
      await refresh();
      await sync(true);
    } catch (e) {
      toast(String(e), "error");
    }
  }

  /** The chosen calendar of an account, as the status reports it. */
  function calendarLabel(a: { calendar: string | null; needs_calendar: boolean }): string {
    return a.needs_calendar ? t("side.chooseCalendar") : (a.calendar ?? t("side.primaryCalendar"));
  }

  async function showDeviceCode() {
    try {
      deviceCode = await api.recoveryCode();
    } catch (e) {
      toast(String(e), "error");
    }
  }

  const accountName = (a: AccountName) => accountLabel(a);

  let newAccount = $state<{ name: string; provider: Provider } | null>(null);

  async function addAccount() {
    if (!newAccount || !newAccount.name.trim()) return;
    try {
      const id = await api.addAccount(newAccount.name.trim(), newAccount.provider);
      newAccount = null;
      await refresh();
      toast(t("toast.accountAdded", { account: accountName(id) }), "ok");
    } catch (e) {
      toast(String(e), "error");
    }
  }

  async function removeAccount(account: AccountName) {
    if (!confirm(t("side.removeConfirm", { account: accountName(account) }))) return;
    try {
      const warning = await api.removeAccount(account);
      toast(t("toast.accountRemoved", { account: accountName(account) }), "ok");
      if (warning) toast(t("toast.cleanupFailed", { error: warning }), "error");
      await refresh();
    } catch (e) {
      toast(String(e), "error");
    }
  }

  function prioLabel(p: number): string {
    if (p === 0) return "";
    return p <= 2 ? "P1" : p <= 4 ? "P2" : p <= 6 ? "P3" : "P4";
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === "Escape") {
      selected = null;
      showSide = false;
      deviceCode = null;
      viewingEvent = null;
    }
    if (editing || editingEvent || viewingEvent || showReview || deviceCode || (e.target as HTMLElement).closest("input, textarea, select")) return;
    if (e.key === "t") goToday();
    if (e.key === "ArrowLeft" || e.key === "j") move(-1);
    if (e.key === "ArrowRight" || e.key === "k") move(1);
    if (e.key === "c") editing = emptyTask();
    if (e.key === "e") newEvent();
    if (e.key === "a") {
      e.preventDefault();
      showChat = !showChat;
    }
  }

  // Reload when the visible range changes.
  $effect(() => {
    void range;
    untrack(loadRange);
  });

  // Android's back button: each open layer (menu, popover, dialog) is one history
  // entry, so "back" closes the topmost one; with nothing open it leaves the app.
  const layers = $derived(
    [showSide, !!selected, showReview, editorHint, !!clientSetup, !!deviceCode, !!viewingEvent, !!editing, !!editingEvent].filter(Boolean)
      .length,
  );
  let historyDepth = 0;
  let ignorePops = 0;
  $effect(() => {
    const n = layers;
    while (historyDepth < n) history.pushState({ kaboomeLayer: ++historyDepth }, "");
    if (historyDepth > n) {
      // Closed in the UI: drop the entries it no longer needs.
      const extra = historyDepth - n;
      historyDepth = n;
      ignorePops++;
      history.go(-extra);
    }
  });

  function closeTopLayer() {
    if (editingEvent) editingEvent = null;
    else if (editing) editing = null;
    else if (viewingEvent) viewingEvent = null;
    else if (deviceCode) deviceCode = null;
    else if (clientSetup) clientSetup = null;
    else if (editorHint) editorHint = false;
    else if (showReview) showReview = false;
    else if (selected) selected = null;
    else if (showSide) showSide = false;
  }

  function onPopState() {
    if (ignorePops > 0) {
      ignorePops--;
      return;
    }
    historyDepth = Math.max(0, historyDepth - 1);
    closeTopLayer();
  }

  onMount(() => {
    api.hasEditor().then((h) => (hasEditor = h));
    // Deep links: one that started the app, and those arriving while it runs.
    api.takePendingRef().then((r) => {
      if (r) openRef(r);
    });
    const unlisten = listen<string>("open-ref", (e) => {
      api.takePendingRef();
      openRef(e.payload);
    });
    // Folder edits by a harness only show up as a pending count; poll for them.
    const poll = setInterval(refresh, 15_000);
    const tick = setInterval(() => (clock = Date.now()), 30_000);
    const auto = setInterval(() => sync(true), AUTO_SYNC_MS);
    const focus = () => refresh();
    window.addEventListener("focus", focus);
    return () => {
      clearInterval(poll);
      clearInterval(tick);
      clearInterval(auto);
      window.removeEventListener("focus", focus);
      unlisten.then((f) => f());
    };
  });
</script>

<svelte:window onkeydown={onKey} onpopstate={onPopState} />

<div class="app">
  <header class="top">
    <button
      class="icon-btn menu"
      onclick={() => (showSide = !showSide)}
      aria-label={t("header.sidebar")}
      aria-expanded={showSide}
      aria-controls="sidebar"
    >☰</button>
    <div class="brand">
      <img class="logo" src={logoUrl} alt="" />
      <span>Kaboome</span>
    </div>
    <button class="btn" onclick={goToday} aria-label={t("header.todayLabel")} title={t("header.todayKey")}>{t("header.today")}</button>
    <button class="icon-btn" onclick={() => move(-1)} aria-label={view.step === 1 ? t("header.prevDay") : t("header.prevDays", { n: view.step })} title={t("header.prevKey")}>‹</button>
    <button class="icon-btn" onclick={() => move(1)} aria-label={view.step === 1 ? t("header.nextDay") : t("header.nextDays", { n: view.step })} title={t("header.nextKey")}>›</button>
    <h1 aria-live="polite">{fmtMonthRange(start, lastShown)}</h1>
    <span class="spacer"></span>

    {#if hasEditor}
      <button class="btn wide" class:on={showChat} onclick={() => (showChat = !showChat)} aria-pressed={showChat} aria-label={t("header.assistant")} title={t("header.assistantKey")}>
        <span aria-hidden="true">✦</span><span class="label" aria-hidden="true">{t("header.assistant")}</span>
      </button>
      <!-- Review is for changes in the data folder (agents, VS Code): desktop only. -->
      <button
        class="btn review"
        class:attention={pending > 0}
        onclick={openReview}
        aria-label={pending > 0 ? tn("header.review", pending) : t("header.review")}
      >
        {t("header.review")}
        {#if pending > 0}<span class="badge" aria-hidden="true">{pending}</span>{/if}
      </button>
    {/if}
    <button
      class="btn sync"
      onclick={() => sync(false)}
      disabled={syncing || !status?.open}
      aria-busy={syncing}
      aria-label={syncing ? t("header.syncing") : t("header.syncLabel")}
    >
      <span class:spin={syncing} aria-hidden="true">⟳</span>
      <span class="label" aria-hidden="true">{syncing ? t("header.syncing") : t("header.sync")}</span>
      {#if changes.changed + changes.waiting > 0}
        <span class="badge" title={tn("header.unsynced", changes.changed + changes.waiting)} aria-hidden="true">{changes.changed + changes.waiting}</span>
      {/if}
    </button>
  </header>

  <div class="main">
    {#if showSide}
      <div class="side-backdrop" role="presentation" onclick={() => (showSide = false)}></div>
    {/if}
    <aside class="side" class:open={showSide} id="sidebar" aria-label={t("side.label")}>
      <div class="creates">
        <button class="create" onclick={() => (editing = emptyTask())} title={t("side.newTaskKey")} disabled={!status?.open}>
          <span class="plus" aria-hidden="true">＋</span> {t("side.newTask")}
        </button>
        <button class="create small" onclick={() => newEvent()} title={t("side.newEventKey")} disabled={!status?.open}>
          <span class="plus" aria-hidden="true">＋</span> {t("side.newEvent")}
        </button>
      </div>

      <section aria-labelledby="view-title">
        <h3 id="view-title">{t("side.view")} <span class="count">{weeks}</span></h3>
        <div class="views" role="radiogroup" aria-labelledby="view-title">
          {#each VIEWS as v (v.id)}
            <button role="radio" aria-checked={view.id === v.id} class:on={view.id === v.id} onclick={() => setView(v)}>{t(v.label)}</button>
          {/each}
        </div>
      </section>

      <section aria-labelledby="lang-title">
        <h3 id="lang-title">{t("side.language")}</h3>
        <div class="views" role="radiogroup" aria-labelledby="lang-title">
          {#each LOCALES as l (l.id)}
            <button role="radio" aria-checked={i18n.locale === l.id} class:on={i18n.locale === l.id} onclick={() => i18n.set(l.id)} lang={l.id}>{l.label}</button>
          {/each}
        </div>
      </section>

      <section aria-labelledby="tasks-title">
        <h3 id="tasks-title">{t("side.tasks")} <span class="count">{openTasks.length}</span></h3>
        {#if openTasks.length === 0}
          <p class="muted">{t("side.noTasks")} <kbd>c</kbd>.</p>
        {/if}
        <ul class="tasks">
          {#each openTasks as task (task.uid)}
            <li class:late={task.late} class:running={!!task.running_since}>
              <input
                type="checkbox"
                checked={task.done}
                onchange={(e) => toggleDone(task, (e.currentTarget as HTMLElement).getBoundingClientRect())}
                aria-label={t("side.taskDone", { title: task.title })}
              />
              <button class="task" onclick={() => (editing = task)} aria-label={t(task.late ? "side.editTaskLate" : "side.editTask", { title: task.title })}>
                <span class="tt">
                  {#if prioLabel(task.priority)}<span class="prio p{prioLabel(task.priority)}">{prioLabel(task.priority)}</span>{/if}
                  {task.title}
                </span>
                <span class="meta">
                  <i class="dot {task.account}"></i>
                  {#if task.repeat}↻ {/if}{fmtMinutes(task.duration_min)}
                  {#if task.due && !task.repeat}· {t("side.due", { date: fmtDayMonth(new Date(task.due)) })}{/if}
                  {#if task.running_since}· <b class="run">{t("work.running", { time: fmtMinutes(runningMin(task)) })}</b>{:else if task.late}· <b>{t("side.doesNotFit")}</b>{:else if task.next_block}· {t("side.nextBlock", { date: fmtDayMonth(new Date(task.next_block)), time: fmtTime(new Date(task.next_block)) })}{/if}
                  {#if task.worked_min > 0 && !task.running_since}· {t("work.worked", { time: fmtMinutes(task.worked_min) })}{/if}
                </span>
              </button>
              {#if task.checklist.lines.length || task.checklist.error}
                <div class="lines">
                  <Checklist
                    checklist={task.checklist}
                    compact
                    onStep={async (key, delta) => {
                      await api.checkLine(task.work_uid, key, delta);
                      await refresh();
                    }}
                    onLeft={async (key, minutes) => {
                      await api.setLineRemaining(task.work_uid, key, minutes);
                      await refresh();
                    }}
                    onError={(m) => toast(m, "error")}
                  />
                </div>
              {/if}
              {#if task.running_since}
                <button class="play pause" onclick={() => pauseTask(task.title)} title={t("work.pauseLabel", { title: task.title })} aria-label={t("work.pauseLabel", { title: task.title })}>⏸</button>
              {:else}
                <button
                  class="play"
                  onclick={(e) => startTask({ uid: task.work_uid, title: task.title }, (e.currentTarget as HTMLElement).getBoundingClientRect())}
                  title={t("work.start")}
                  aria-label={t("work.startLabel", { title: task.title })}
                >▶</button>
              {/if}
            </li>
          {/each}
        </ul>
        {#if doneTasks.length}
          <button class="link" onclick={() => (showDone = !showDone)} aria-expanded={showDone}>
            <span aria-hidden="true">{showDone ? "▾" : "▸"}</span> {t("side.done", { n: doneTasks.length })}
          </button>
          {#if showDone}
            <ul class="tasks done">
              {#each doneTasks as task (task.uid)}
                <li>
                  <input type="checkbox" checked onchange={() => toggleDone(task)} aria-label={t("side.taskDone", { title: task.title })} />
                  <button class="task" onclick={() => (editing = task)} aria-label={t("side.editTask", { title: task.title })}>
                    <span class="tt">✅ {task.title}</span>
                    {#if task.worked_min > 0}<span class="meta">{t("work.worked", { time: fmtMinutes(task.worked_min) })}</span>{/if}
                  </button>
                </li>
              {/each}
            </ul>
          {/if}
        {/if}
      </section>

      <section aria-labelledby="cal-title">
        <h3 id="cal-title">{t("side.calendars")}</h3>
        <ul class="accs">
          {#each status?.accounts ?? [] as a (a.account)}
            <li class="acc">
              <input
                type="checkbox"
                id="show-{a.account}"
                checked={!hidden[a.account]}
                onchange={() => (hidden[a.account] = !hidden[a.account])}
              />
              <label for="show-{a.account}">
                <i class="dot" style={accountStyle(a.account)} aria-hidden="true"></i>
                <span>
                  {accountName(a.account)}
                  <small>{t(a.provider === "outlook" ? "side.outlook" : "side.google")} · {a.email ?? t("side.notSignedIn")}{#if a.expired}<span class="expired"> · {t("side.expired")}</span>{/if}</small>
                </span>
              </label>
              {#if a.email}
                <button
                  class="calpick"
                  class:needs={a.needs_calendar}
                  onclick={() => pickCalendar(a.account)}
                  aria-expanded={picking?.account === a.account}
                  aria-controls="calendars-{a.account}"
                  aria-label={t("side.calendarForChange", { account: accountName(a.account), calendar: calendarLabel(a) })}
                >{calendarLabel(a)} <span aria-hidden="true">▾</span></button>
              {/if}
              <div class="acts">
                {#if status?.backend === "Mock"}
                  <!-- The mock needs no login. -->
                {:else if a.email}
                  {#if a.expired}
                    <!-- Same login flow: keeps the calendar and Kaboome's entries in it. -->
                    <button
                      class="btn small primary"
                      onclick={() => login(a.account)}
                      disabled={loggingIn !== null}
                      aria-label={t("side.signInAgainLabel", { account: accountName(a.account) })}
                      aria-busy={loggingIn === a.account}
                    >{loggingIn === a.account ? t("side.waiting") : t("side.signInAgain")}</button>
                  {/if}
                  <button class="link small" onclick={() => logout(a.account)} aria-label={t("side.signOutLabel", { account: accountName(a.account) })}>{t("side.signOut")}</button>
                {:else}
                  <button
                    class="btn small primary"
                    onclick={() => login(a.account)}
                    disabled={loggingIn !== null}
                    aria-label={t("side.signInLabel", { account: accountName(a.account) })}
                    aria-busy={loggingIn === a.account}
                  >{loggingIn === a.account ? t("side.waiting") : t("side.signIn")}</button>
                {/if}
                {#if !a.private}
                  <button
                    class="link small danger"
                    onclick={() => removeAccount(a.account)}
                    aria-label={t("side.removeLabel", { account: accountName(a.account) })}
                    title={t("side.removeLabel", { account: accountName(a.account) })}
                  >✕</button>
                {/if}
              </div>
            </li>
            {#if picking?.account === a.account}
              <li class="choices" id="calendars-{a.account}">
                {#if picking.choices === null}
                  <span class="muted" role="status">{t("side.loadingCalendars")}</span>
                {:else}
                  <fieldset>
                    <legend>{t("side.calendarFor", { account: accountName(a.account) })}</legend>
                    {#each picking.choices as c (c.id)}
                      <label>
                        <input
                          type="radio"
                          name="cal-{a.account}"
                          checked={!a.needs_calendar && (a.calendar === null ? c.primary : a.calendar === c.name)}
                          onchange={() => chooseCalendar(a.account, c)}
                        />
                        {c.name}{c.primary ? t("side.primarySuffix") : ""}
                      </label>
                    {/each}
                  </fieldset>
                  <p class="muted">{t("side.switchHint")}</p>
                {/if}
              </li>
            {/if}
          {/each}
        </ul>
        {#if status?.open}
          {#if newAccount}
            <form class="addacc" onsubmit={(e) => { e.preventDefault(); addAccount(); }}>
              <input
                type="text"
                bind:value={newAccount.name}
                placeholder={t("side.newCalendarName")}
                aria-label={t("side.newCalendarName")}
                maxlength="80"
                required
              />
              <select bind:value={newAccount.provider} aria-label={t("side.provider")}>
                <option value="google">{t("side.google")}</option>
                <option value="outlook">{t("side.outlook")}</option>
              </select>
              <button class="btn small primary" type="submit">{t("side.add")}</button>
              <button class="link small" type="button" onclick={() => (newAccount = null)}>{t("common.cancel")}</button>
            </form>
          {:else}
            <button class="link small" onclick={() => (newAccount = { name: "", provider: "google" })}>+ {t("side.addCalendar")}</button>
          {/if}
        {/if}
        <div class="legend" aria-label={t("side.legend")}>
          <span><i class="sw block-free" aria-hidden="true"></i>{t("side.taskFree")}</span>
          <span><i class="sw block-busy" aria-hidden="true"></i>{t("side.taskBusy")}</span>
          <span><i class="sw block-worked" aria-hidden="true"></i>✅ {t("side.taskWorked")}</span>
          <span><i class="sw block-missed" aria-hidden="true"></i>{t("side.taskMissed")}</span>
        </div>
      </section>

      <footer class="muted">
        {#if status?.open}
          <button class="link" onclick={showDeviceCode}>{t("side.addDevice")}</button>
          <br />
          {#if hasEditor}
            <button class="link" onclick={() => openEditor()} title={t("header.vscodeTitle")}>{t("header.vscode")} …</button>
            <br />
          {/if}
        {/if}
        {#if status}
          {status.backend === "-" ? t("side.notConnected") : status.backend} · {lastSync ? t("side.lastSync", { time: fmtTime(lastSync) }) : t("side.neverSynced")}
          {#if hasEditor}<br /><span class="path" title={status.dir}>{status.dir}</span>{/if}
        {/if}
      </footer>
    </aside>

    <main class="cal" aria-label={t("main.calendar")}>
      {#if onboarding}
        <Setup
          onDone={() => {
            onboarding = false;
            refresh();
          }}
        />
      {:else if status && !status.open}
        <div class="setup">
          <h2>{t("main.cannotOpen")}</h2>
          <p>{status.error}</p>
          <p class="path">{status.dir}</p>
        </div>
      {:else}
        <view.component
          {start}
          days={view.days}
          items={visible}
          {tasks}
          {lateTasks}
          {highlight}
          onSelect={selectItem}
          onCreate={newEvent}
          onStart={(d) => (start = d)}
          onReschedule={reschedule}
          onPlay={playBlock}
          onCheck={checkItem}
        />
      {/if}
    </main>
    {#if showChat}
      <ChatPanel
        onProposals={async () => {
          await refresh();
          reviewItems = await api.review();
        }}
        onClose={() => (showChat = false)}
      />
    {/if}
  </div>

  {#if selected}
    <div class="pop-backdrop" role="presentation" onclick={() => (selected = null)}></div>
    <div class="popover" role="dialog" aria-label={t("pop.event", { title: selected.item.title || t("common.untitledPlain") })} style="left: {selected.x}px; top: {selected.y}px">
      <div class="pop-title">
        <i class="dot" style={accountStyle(selected.item.account)} aria-hidden="true"></i>
        {selected.item.title || t("common.untitled")}
      </div>
      <div class="muted">{fmtRange(new Date(selected.item.start), new Date(selected.item.end))}</div>
      {#if selected.item.location}<div><span aria-hidden="true">📍</span> {t("pop.location", { location: selected.item.location })}</div>{/if}
      <div class="chips">
        <span class="chip">{accountName(selected.item.account)}</span>
        <span class="chip">{t(selected.item.busy ? "common.busy" : "common.free")}</span>
        <span class="chip">
          {t(selected.item.origin === "google" ? "pop.fromGoogle" : selected.item.encrypted ? "common.encrypted" : "common.plaintext")}
        </span>
      </div>
      <button class="btn close" onclick={() => (selected = null)}>{t("common.close")}</button>
    </div>
  {/if}

  {#if viewingEvent}
    <div class="hint-backdrop" role="presentation" onclick={() => (viewingEvent = null)}></div>
    <div class="hint" role="dialog" aria-modal="true" aria-labelledby="view-title">
      <h2 id="view-title">{viewingEvent.title || t("common.untitled")}</h2>
      <p>{fmtRange(new Date(viewingEvent.start), new Date(viewingEvent.end))}</p>
      <p class="muted">{t("details.readOnly")}</p>
      <EventDetails event={viewingEvent} onError={(m) => toast(m, "error")} />
      <div class="row">
        <NativeRemove event={viewingEvent} onRemove={removeViewed} />
        <span class="spacer"></span>
        <button class="btn primary" onclick={() => (viewingEvent = null)}>{t("common.close")}</button>
      </div>
    </div>
  {/if}

  {#if deviceCode}
    <div class="hint-backdrop" role="presentation" onclick={() => (deviceCode = null)}></div>
    <div class="hint" role="dialog" aria-modal="true" aria-labelledby="device-title">
      <h2 id="device-title">{t("device.title")}</h2>
      <p>{t("device.how")}</p>
      <p><strong>{t("device.warnStrong")}</strong> {t("device.warn")}</p>
      <Qr text={deviceCode} />
      <output class="code" aria-label={t("common.recoveryCode")}>{deviceCode}</output>
      <div class="row">
        <button class="btn" onclick={() => navigator.clipboard.writeText(deviceCode ?? "").catch(() => {})}>{t("common.copy")}</button>
        <span class="spacer"></span>
        <button class="btn primary" onclick={() => (deviceCode = null)}>{t("common.done")}</button>
      </div>
    </div>
  {/if}

  {#if clientSetup}
    {@const p = clientSetup.provider}
    <div class="hint-backdrop" role="presentation" onclick={() => (clientSetup = null)}></div>
    <div class="hint" role="dialog" aria-modal="true" aria-labelledby="client-title">
      <h2 id="client-title">{t(p === "google" ? "clientSetup.titleGoogle" : "clientSetup.titleOutlook")}</h2>
      <p>{t(p === "google" ? "clientSetup.whyGoogle" : "clientSetup.whyOutlook")}</p>
      <ol>
        <li>
          {t(p === "google" ? "clientSetup.step1Google" : "clientSetup.step1Outlook")}
          <button class="link" onclick={() => api.openUrl(SETUP_DOCS[p]).catch((e) => toast(String(e), "error"))}
            >{t("clientSetup.guide")}</button
          >
        </li>
        <li>{t(p === "google" ? "clientSetup.step2Google" : "clientSetup.step2Outlook")}</li>
      </ol>
      <p class="muted">{t(p === "google" ? "clientSetup.folderGoogle" : "clientSetup.folderOutlook", { dir: status?.dir ?? "" })}</p>
      <div class="row">
        <span class="spacer"></span>
        <button class="btn" onclick={() => (clientSetup = null)}>{t("common.cancel")}</button>
        <label class="btn primary">
          {t("clientSetup.pick")}
          <input type="file" accept=".json,application/json" hidden onchange={importClientFile} />
        </label>
      </div>
    </div>
  {/if}

  {#if editorHint}
    <div class="hint-backdrop" role="presentation" onclick={() => (editorHint = false)}></div>
    <div class="hint" role="dialog" aria-modal="true" aria-labelledby="hint-title">
      <h2 id="hint-title">{t("expert.title")}</h2>
      <p>{t("expert.p1")}</p>
      <p><strong>{t("expert.p2Strong")}</strong> {t("expert.p2")}</p>
      <div class="row">
        <label><input type="checkbox" onchange={(e) => { try { localStorage.setItem(HINT_KEY, (e.target as HTMLInputElement).checked ? "1" : "0"); } catch { /* ignore */ } }} /> {t("expert.dontShow")}</label>
        <span class="spacer"></span>
        <button class="btn" onclick={() => (editorHint = false)}>{t("common.cancel")}</button>
        <button class="btn primary" onclick={() => openEditor(true)}>{t("expert.open")}</button>
      </div>
    </div>
  {/if}

  {#if editingEvent}
    <EventEditor event={editingEvent} onSave={saveEvent} onDelete={deleteEvent} onClose={() => (editingEvent = null)} />
  {/if}

  {#if editing}
    <TaskEditor
      task={editing}
      live={tasks.find((x) => x.uid === editing!.uid) ?? editing}
      onSave={saveTask}
      onDelete={deleteTask}
      onClose={() => (editing = null)}
      onChanged={refresh}
    />
  {/if}

  {#if showReview}
    <ReviewDrawer
      items={reviewItems}
      onApprove={async (keys, plain) => {
        await api.approve(keys, plain);
        toast(tn("toast.approved", keys.length), "ok");
        await refresh();
        reviewItems = await api.review();
      }}
      onReject={async (keys) => {
        await api.reject(keys);
        toast(tn("toast.rejected", keys.length), "ok");
        await refresh();
        reviewItems = await api.review();
      }}
      onClose={() => (showReview = false)}
    />
  {/if}

  <Cheer />
  <div class="toasts" role="status" aria-live="polite">
    {#each toasts as t (t.id)}
      <div class="toast {t.kind}" role={t.kind === "error" ? "alert" : undefined}>{t.text}</div>
    {/each}
  </div>
</div>

<style>
  .app {
    display: flex;
    flex-direction: column;
    height: 100%;
  }
  .top {
    height: 64px;
    flex: none;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 0 16px;
    border-bottom: 1px solid var(--line);
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: 20px;
    width: 232px;
    color: var(--text-soft);
  }
  .logo {
    width: 36px;
    height: 36px;
    flex: none;
  }
  h1 {
    margin: 0 0 0 8px;
    font-size: 22px;
    font-weight: 400;
    white-space: nowrap;
  }
  .top .btn {
    white-space: nowrap;
  }
  .wide .label {
    margin-left: 6px;
  }
  @media (max-width: 1180px) {
    .brand {
      width: auto;
    }
    .brand span:last-child,
    .wide .label {
      display: none;
    }
  }
  .spacer {
    flex: 1;
  }
  .btn.on {
    background: var(--accent-soft);
    border-color: var(--accent-soft);
  }
  .review.attention {
    border-color: var(--warn);
    background: var(--warn-soft);
    color: var(--warn);
  }
  .badge {
    background: var(--warn);
    color: var(--bg);
    border-radius: 999px;
    padding: 0 7px;
    margin-left: 6px;
    font-size: 12px;
  }
  .sync span {
    display: inline-block;
  }
  .spin {
    animation: spin 1s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  .main {
    flex: 1;
    display: flex;
    min-height: 0;
  }
  .side {
    width: 264px;
    flex: none;
    padding: 12px 12px 12px 16px;
    display: flex;
    flex-direction: column;
    gap: 18px;
    overflow-y: auto;
  }
  .creates {
    display: flex;
    gap: 8px;
  }
  .create.small {
    padding: 14px 16px 14px 12px;
  }
  .create {
    align-self: flex-start;
    display: flex;
    align-items: center;
    gap: 10px;
    border: 0;
    border-radius: 16px;
    padding: 14px 20px 14px 16px;
    background: var(--surface);
    box-shadow: var(--shadow);
    font-weight: 500;
  }
  .create:hover {
    background: var(--bg-hover);
  }
  .plus {
    font-size: 22px;
    color: var(--accent);
  }
  h3 {
    margin: 0 0 6px;
    font-size: 13px;
    font-weight: 600;
  }
  .count {
    color: var(--text-soft);
    font-weight: 400;
  }
  .muted {
    color: var(--text-soft);
    font-size: 12px;
  }
  .tasks {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .tasks li {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-start;
    gap: 6px;
    border-radius: 8px;
    padding: 4px 4px;
  }
  .tasks li .lines {
    order: 3;
    flex-basis: 100%;
    padding: 0 4px 2px 24px;
  }
  .tasks li:hover {
    background: var(--bg-hover);
  }
  .tasks li.late {
    background: var(--danger-soft);
  }
  .tasks li.running {
    background: var(--accent-soft);
  }
  .meta .run {
    color: var(--accent);
  }
  /* ▶ / ⏸ next to an open task: always there, also on phones (no hover). */
  .play {
    flex: none;
    width: 26px;
    height: 26px;
    border-radius: 50%;
    border: 1px solid var(--line);
    background: var(--surface);
    color: var(--text-soft);
    font-size: 11px;
    line-height: 1;
    padding: 0;
    display: grid;
    place-items: center;
    cursor: pointer;
    transition:
      transform 0.12s ease,
      background 0.12s ease;
  }
  .play:hover,
  .play.pause {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--bg);
  }
  .play:active {
    transform: scale(0.9);
  }
  .tasks input {
    margin-top: 3px;
  }
  .task {
    border: 0;
    background: none;
    text-align: left;
    padding: 0;
    display: flex;
    flex-direction: column;
    min-width: 0;
    flex: 1;
  }
  .tt {
    font-size: 13px;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .done .tt {
    text-decoration: line-through;
    color: var(--text-soft);
  }
  .meta {
    font-size: 11px;
    color: var(--text-soft);
  }
  .late .meta b {
    color: var(--danger);
  }
  .prio {
    font-size: 10px;
    font-weight: 700;
    border-radius: 4px;
    padding: 0 4px;
    margin-right: 4px;
    background: var(--bg-hover);
  }
  .pP1 {
    background: var(--danger-soft);
    color: var(--danger);
  }
  .pP2 {
    background: var(--warn-soft);
    color: var(--warn);
  }
  .dot {
    width: 10px;
    height: 10px;
    border-radius: 50%;
    display: inline-block;
    flex: none;
  }
  .dot {
    background: var(--acc, var(--cal-0));
  }
  .addacc {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
    margin: 4px 0 8px;
  }
  .addacc input {
    flex: 1 1 120px;
    min-width: 0;
  }
  .danger,
  .expired {
    color: var(--danger);
  }
  .views {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }
  .views button {
    border: 1px solid var(--line);
    background: none;
    border-radius: 999px;
    padding: 4px 10px;
    font-size: 12px;
  }
  .views button.on {
    background: var(--accent-soft);
    border-color: var(--accent-soft);
    font-weight: 600;
  }
  .accs {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .acc {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 0;
  }
  .acc label {
    display: flex;
    align-items: center;
    gap: 8px;
    flex: 1;
    min-width: 0;
  }
  /* Checkbox | name and login | sign in/out; the calendar choice below the name. */
  .acc {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    column-gap: 8px;
  }
  .acc > .acts {
    grid-column: 3;
    grid-row: 1;
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .calpick {
    grid-column: 2 / 4;
    grid-row: 2;
    justify-self: start;
    white-space: nowrap;
    margin-left: 18px;
    text-align: left;
    border: 0;
    background: none;
    padding: 0 0 2px;
    font-size: 11px;
    color: var(--text-soft);
  }
  .calpick.needs {
    color: var(--warn);
    font-weight: 600;
  }
  .choices {
    padding: 4px 0 8px 26px;
  }
  .choices fieldset {
    border: 0;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 13px;
  }
  .choices legend {
    font-size: 11px;
    color: var(--text-soft);
    padding: 0;
    margin-bottom: 2px;
  }
  .choices label {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .btn.small {
    padding: 4px 12px;
    font-size: 12px;
  }
  .link.small {
    padding: 4px 0;
  }
  .acc label > span {
    display: flex;
    flex-direction: column;
    font-size: 13px;
  }
  .acc small {
    color: var(--text-soft);
    font-size: 11px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .acc label > span {
    min-width: 0;
  }
  .legend {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-top: 8px;
    font-size: 12px;
    color: var(--text-soft);
  }
  .sw {
    display: inline-block;
    width: 22px;
    height: 12px;
    border-radius: 3px;
    margin-right: 8px;
    vertical-align: -1px;
  }
  .sw.block-busy {
    background: var(--task);
  }
  .sw.block-free {
    background: var(--task-free-bg);
    border-left: 3px solid var(--task);
  }
  .sw.block-worked {
    background: var(--task);
    border-left: 3px solid color-mix(in srgb, var(--task) 70%, #000);
  }
  .sw.block-missed {
    border: 1px dashed color-mix(in srgb, var(--task) 60%, transparent);
  }
  .link {
    border: 0;
    background: none;
    color: var(--text-soft);
    font-size: 12px;
    padding: 6px 0;
  }
  footer {
    margin-top: auto;
    line-height: 1.6;
  }
  .path {
    display: block;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .cal {
    flex: 1;
    min-width: 0;
    border-left: 1px solid var(--line);
  }
  .setup {
    padding: 48px;
    max-width: 640px;
  }
  .setup .path {
    user-select: text;
    color: var(--text-soft);
  }
  kbd {
    border: 1px solid var(--line);
    border-radius: 4px;
    padding: 0 4px;
    font-size: 11px;
  }
  .hint-backdrop {
    position: fixed;
    inset: 0;
    background: rgb(0 0 0 / 32%);
    z-index: 20;
  }
  .hint {
    position: fixed;
    z-index: 21;
    top: 50%;
    left: 50%;
    transform: translate(-50%, -50%);
    width: min(520px, calc(100vw - 32px));
    max-height: calc(100vh - 48px);
    overflow-y: auto;
    background: var(--surface);
    border-radius: 16px;
    box-shadow: var(--shadow);
    padding: 20px 24px;
  }
  .hint h2 {
    margin: 0 0 8px;
    font-size: 20px;
    font-weight: 500;
  }
  .hint p {
    color: var(--text-soft);
  }
  .hint .row {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-top: 12px;
  }
  .hint label {
    font-size: 13px;
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .pop-backdrop {
    position: fixed;
    inset: 0;
    z-index: 10;
  }
  .popover {
    position: fixed;
    z-index: 11;
    width: 320px;
    background: var(--surface);
    border-radius: 12px;
    box-shadow: var(--shadow);
    padding: 16px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    user-select: text;
  }
  .pop-title {
    font-size: 18px;
    display: flex;
    gap: 10px;
    align-items: center;
  }
  .chips {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
  }
  .toasts {
    position: fixed;
    left: 24px;
    bottom: 24px;
    z-index: 30;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .toast {
    background: #323232;
    color: #fff;
    border-radius: 6px;
    padding: 12px 16px;
    max-width: 480px;
    box-shadow: var(--shadow);
  }
  .toast.error {
    background: #8c1d18;
  }
  .toast.ok {
    background: #1e5631;
  }
  .code {
    display: block;
    font: 600 15px/1.6 ui-monospace, "SF Mono", Menlo, monospace;
    word-break: break-all;
    background: var(--bg-hover);
    border-radius: 8px;
    padding: 12px 14px;
    user-select: text;
  }
  .popover .close {
    align-self: flex-end;
  }
  .menu,
  .side-backdrop {
    display: none;
  }

  /* Phones and narrow windows: the sidebar becomes a drawer. */
  @media (max-width: 760px) {
    .top {
      height: 56px;
      padding: 0 8px;
      gap: 4px;
    }
    .menu {
      display: inline-grid;
    }
    .brand,
    .wide,
    .sync .label {
      display: none;
    }
    h1 {
      font-size: 16px;
      margin: 0;
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
      min-width: 0;
    }
    .btn {
      padding: 7px 10px;
    }
    .side {
      position: fixed;
      z-index: 15;
      top: 0;
      bottom: 0;
      left: 0;
      width: min(300px, 85vw);
      background: var(--bg);
      box-shadow: var(--shadow);
      transform: translateX(-105%);
      /* Hidden also for screen readers and UI automation while closed. */
      visibility: hidden;
      transition:
        transform 0.2s,
        visibility 0.2s;
      padding-top: calc(12px + env(safe-area-inset-top));
    }
    .side.open {
      transform: none;
      visibility: visible;
    }
    .side-backdrop {
      display: block;
      position: fixed;
      inset: 0;
      z-index: 14;
      background: rgb(0 0 0 / 32%);
    }
    .cal {
      border-left: 0;
    }
    .toasts {
      left: 12px;
      right: 12px;
      bottom: 12px;
    }
  }
  @media (max-width: 480px) {
    .top {
      gap: 2px;
      padding: 0 4px;
    }
    .top .btn {
      padding: 6px 9px;
      font-size: 13px;
    }
    .top .icon-btn {
      width: 30px;
    }
    h1 {
      font-size: 15px;
      flex: 1 1 0;
    }
    /* Buttons keep their size; only the month title gives way (ellipsis). */
    .top > :not(h1) {
      flex-shrink: 0;
    }
    .spacer {
      display: none;
    }
  }
</style>
