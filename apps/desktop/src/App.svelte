<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { VIEWS, initialView, rememberView, type CalendarView } from "./lib/views";
  import { jsonAccept } from "./lib/files";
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
  import { THEMES, theme } from "./lib/theme.svelte";
  import UpdateBanner from "./lib/UpdateBanner.svelte";
  import UpdateSettings from "./lib/UpdateSettings.svelte";
  import { cancelPermission, resumeUpdate, updates, watchUpdates } from "./lib/updates.svelte";
  import { changes, onChange, synced } from "./lib/changes.svelte";
  import Cheer, { cheer, cheerLine } from "./lib/Cheer.svelte";
  import { accountLabel, accountStyle, accounts, STATES } from "./lib/accounts.svelte";
  import { matchSuggestion, suggestions } from "./lib/rrule";
  import { api, dayKey, emptyEvent, emptyTask, parseDay, taskOf, type Alarms, type AccountName, type CalendarChoice, type Provider, type CalItem, type EventDto, type ReviewItem, type Shared, type ContextCalendar, type StateDto, type Status, type SyncResult, type TaskDto } from "./lib/api";
  import { addDays, fmtDayMonth, fmtMinutes, fmtMonthRange, isoWeek, fmtRange, fmtTime, fromLocalInput, sameDay, startOfDay, startOfWeek, toLocalInput } from "./lib/dates";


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
  /** The background sync is running (the folder answers "busy" meanwhile). */
  let bgSyncing = $state(false);
  let lastSync = $state<Date | null>(null);
  let toasts = $state<{ id: number; text: string; kind: "ok" | "error" | "info" }[]>([]);
  let hidden = $state<Record<string, boolean>>({});
  let showDone = $state(false);
  // Three panels: task list, calendar, assistant. Any combination on wide
  // screens (at least one), one at a time on phones and narrow windows.
  type Panel = "tasks" | "calendar" | "chat";
  const PANELS_KEY = "kaboome.panels";
  function loadPanels(): Record<Panel, boolean> {
    try {
      const p = JSON.parse(localStorage.getItem(PANELS_KEY) ?? "null");
      if (p && typeof p === "object" && (p.tasks || p.calendar || p.chat)) return { tasks: !!p.tasks, calendar: !!p.calendar, chat: !!p.chat };
    } catch {
      // Unreadable: the default.
    }
    return { tasks: true, calendar: true, chat: false };
  }
  let panels = $state<Record<Panel, boolean>>(loadPanels());
  /** Phones: the one panel shown. */
  let solo = $state<Panel>("calendar");
  let narrow = $state(window.matchMedia("(max-width: 760px)").matches);
  $effect(() => localStorage.setItem(PANELS_KEY, JSON.stringify(panels)));
  const show = $derived.by(() => {
    const want = narrow ? { tasks: solo === "tasks", calendar: solo === "calendar", chat: solo === "chat" } : { ...panels };
    want.chat = want.chat && hasEditor;
    if (!want.tasks && !want.chat) want.calendar = true;
    return want;
  });
  const showChat = $derived(show.chat);
  function togglePanel(p: Panel) {
    if (narrow) {
      solo = solo === p ? "calendar" : p;
      return;
    }
    const next = { ...panels, [p]: !panels[p] };
    if (!hasEditor) next.chat = false;
    if (next.tasks || next.calendar || next.chat) panels = next;
  }
  function openPanel(p: Panel) {
    panels = { ...panels, [p]: true };
    solo = p;
  }
  function closePanel(p: Panel) {
    panels = { ...panels, [p]: false };
    if (solo === p) solo = "calendar";
  }

  // Event search (title, place, notes), from the header.
  type Hit = Awaited<ReturnType<typeof api.searchEvents>>[number];
  let searching = $state<{ query: string; hits: Hit[]; busy: boolean } | null>(null);
  let searchTimer: ReturnType<typeof setTimeout> | undefined;
  function onSearchInput() {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(runSearch, 180);
  }
  async function runSearch() {
    if (!searching) return;
    const q = searching.query;
    searching.busy = true;
    try {
      const hits = await api.searchEvents(q);
      if (searching?.query === q) searching = { query: q, hits, busy: false };
    } catch (e) {
      toast(String(e), "error");
      if (searching) searching.busy = false;
    }
  }
  function jumpTo(hit: Hit) {
    searching = null;
    if (!show.calendar) {
      if (narrow) solo = "calendar";
      else panels = { ...panels, calendar: true };
    }
    start = view.startFor(new Date(hit.start));
    highlight = hit.uid;
    setTimeout(() => (highlight = null), 4000);
  }
  function hitWhen(h: Hit): string {
    const s = new Date(h.start);
    return h.all_day ? fmtDayMonth(s) : `${fmtDayMonth(s)} ${fmtTime(s)}`;
  }
  const android = /Android/i.test(navigator.userAgent);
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
  /** The calendar choice of an account; `forGroup`: which calendar the group shares (sharing as a group). */
  let picking = $state<{ account: AccountName; choices: CalendarChoice[] | null; forGroup?: boolean } | null>(null);
  /** Set up is shown until the user finishes it, even once the folder exists
   *  (the recovery code must not vanish on the next status poll). */
  let onboarding = $state(false);
  /** Where the setup starts: a new device, or only the calendar sign-in. */
  let setupStart = $state<"choose" | "connect">("choose");
  let connectHinted = false;

  /** Opens the setup at the calendar sign-in (the private calendar is not connected). */
  function openConnect() {
    setupStart = "connect";
    onboarding = true;
    openPanel("calendar");
  }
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
  /** Days whose committed tasks did not fit at the last sync. */
  let lateDays = $state<Set<string>>(new Set());
  /** Done tasks are gone (only their worked time stays in the calendar); a
   *  recurring task's occurrence that is done drops out until the next one. */
  const openTasks = $derived(tasks.filter((t) => !t.done));
  const categories = $derived([...new Set(tasks.filter((t) => !t.group && t.category).map((t) => t.category))].sort((a, b) => a.localeCompare(b)));
  /** How the list is split: by day (today, tomorrow, later; the default) or by category. */
  const LIST_MODE_KEY = "kaboome.taskListMode";
  let listMode = $state<"days" | "categories">(localStorage.getItem(LIST_MODE_KEY) === "categories" ? "categories" : "days");
  $effect(() => localStorage.setItem(LIST_MODE_KEY, listMode));
  type TaskGroup = { key: string; label: string; group: boolean; day: Date | null; tasks: TaskDto[] };
  /** The task list by category: own categories, then "Other", then one per group. */
  const byCategory = $derived.by(() => {
    const m = new Map<string, TaskGroup>();
    const seen = new Set<string>();
    for (const task of openTasks) {
      // A routine once, with its first open occurrence.
      if (seen.has(task.uid)) continue;
      seen.add(task.uid);
      const key = task.group ? `group:${task.account}` : `cat:${task.category}`;
      const label = task.group ? accountLabel(task.account) : task.category || t("side.uncategorized");
      if (!m.has(key)) m.set(key, { key, label, group: task.group, day: null, tasks: [] });
      m.get(key)!.tasks.push(task);
    }
    const rank = (g: { key: string; group: boolean }) => (g.group ? 2 : g.key === "cat:" ? 1 : 0);
    const list = [...m.values()].sort((a, b) => rank(a) - rank(b) || a.label.localeCompare(b.label));
    // Within a category: committed ones by day first, then the rest as before.
    for (const g of list) g.tasks.sort((a, b) => (a.day ?? "~").localeCompare(b.day ?? "~"));
    return list;
  });
  /** The task list by day: today (and what is left from earlier days or running), tomorrow, later. */
  const byDay = $derived.by(() => {
    const today = startOfDay(new Date(clock));
    const tomorrow = addDays(today, 1);
    const [todayKey, tomorrowKey] = [dayKey(today), dayKey(tomorrow)];
    const groups: TaskGroup[] = [
      { key: "today", label: t("side.today"), group: false, day: today, tasks: [] },
      { key: "tomorrow", label: t("side.tomorrow"), group: false, day: tomorrow, tasks: [] },
      { key: "later", label: t("side.later"), group: false, day: null, tasks: [] },
    ];
    for (const task of openTasks) {
      const d = task.day;
      const i = task.running_since || (d && d <= todayKey) ? 0 : d === tomorrowKey ? 1 : 2;
      groups[i].tasks.push(task);
    }
    // Later: committed ones by day first, then the rest as before.
    groups[2].tasks.sort((a, b) => (a.day ?? "~").localeCompare(b.day ?? "~"));
    return groups;
  });
  const taskGroups = $derived(listMode === "days" ? byDay : byCategory);
  /** Dropping a task on "today" or "tomorrow" in the list commits it to that day. */
  let dropTarget = $state<string | null>(null);
  function dropOnGroup(e: DragEvent, g: TaskGroup) {
    dropTarget = null;
    const uid = e.dataTransfer?.getData("text/x-kaboome-task");
    const task = uid ? tasks.find((x) => x.work_uid === uid) : undefined;
    if (!task) return;
    e.preventDefault();
    if (g.day) void commit(task, g.day);
    else if (task.repeat ? task.moved : task.day) void commit(task, null);
  }
  let states = $state<StateDto[]>([]);
  const activeStates = $derived(states.filter((s) => s.active).map((s) => s.title));
  let alarms = $state<Alarms>({ reminders: [], free_window: null, overrun: null });
  /** The task whose day menu is open. */
  let commitMenu = $state<string | null>(null);
  let logging = $state<{ task: TaskDto; from: string; to: string; done: boolean } | null>(null);
  let splitting = $state<{ task: TaskDto; steps: { title: string; min: number }[] } | null>(null);
  let stateEdit = $state<{ item: StateDto; until: string; from: string; repeat: string; noFocus: boolean; focusMax: string; paused: string[] } | null>(null);
  /** Repetition choices for the state being edited; a rule they do not cover stays as it is. */
  const stateRepeats = $derived.by(() => {
    if (!stateEdit) return [];
    const from = new Date(fromLocalInput(stateEdit.from) ?? stateEdit.item.start);
    const opts = suggestions(from).map((o) => ({ rrule: o.rrule, label: o.label }));
    const cur = stateEdit.item.repeat;
    if (cur && !opts.some((o) => o.rrule === cur)) opts.push({ rrule: cur, label: t("state.repeatOther") });
    return opts;
  });
  let groupDialog = $state<{ kind: "invite" | "join"; account: AccountName; code: string; check: string } | null>(null);
  let keyDialog = $state<{ kind: "code" | "rekey"; value: string } | null>(null);
  /** Re-encrypting after a new personal key: the dialog shows it is busy. */
  let rotating = $state(false);
  /** Our own "are you sure?": window.confirm() does not show in the app's web view. */
  let asking = $state<{ title: string; text: string; ok: string; danger: boolean; resolve: (yes: boolean) => void } | null>(null);
  function ask(title: string, text: string, ok: string, danger = false): Promise<boolean> {
    asking?.resolve(false);
    return new Promise((resolve) => (asking = { title, text, ok, danger, resolve }));
  }
  function answer(yes: boolean) {
    asking?.resolve(yes);
    asking = null;
  }
  let planChat = $state(false);
  const recurringTasks = $derived(tasks.filter((t) => t.repeat));
  /** The next days to commit a task to, from the menu. */
  const nextDays = $derived(Array.from({ length: 8 }, (_, i) => addDays(startOfDay(new Date(clock)), i)));
  const fmtDay = (d: Date) => (sameDay(d, new Date(clock)) ? t("alarm.today") : fmtDayMonth(d));
  const pending = $derived(status?.pending ?? 0);
  const invitations = $derived(reviewItems.filter(i => i.key.startsWith("invite-") && i.item_kind === "event"));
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
      if (!status.open && !status.exists) {
        setupStart = "choose";
        onboarding = true;
      }
      if (!status.open || onboarding) return;
      const seq = ++loadSeq;
      const [from, to] = range;
      const [nextItems, nextTasks, nextStates, nextAlarms] = await Promise.all([api.calendar(from, to), api.tasks(), api.states(), api.alarms()]);
      if (seq === loadSeq) setItems(nextItems);
      setTasks(nextTasks);
      if (JSON.stringify(nextStates) !== JSON.stringify(states)) states = nextStates;
      setAlarms(nextAlarms);
      if (showReview || status.pending > 0) reviewItems = await api.review();
      else reviewItems = [];
    } catch (e) {
      // "Sync is running" is expected while syncing.
      if (!syncing && !bgSyncing) toast(String(e), "error");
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
      if (!syncing && !bgSyncing) toast(String(e), "error");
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
    // Without the private calendar there is nothing to sync with: ask for the sign-in instead of failing.
    if (status?.open && !status.ready) {
      if (!auto) openConnect();
      else if (!connectHinted) {
        // Once per start: changes stay on this device until the sign-in.
        connectHinted = true;
        toast(t("toast.savedLocally"), "info");
      }
      return;
    }
    clearTimeout(syncTimer);
    const taken = changes.changed;
    if (!android && pending > 0) {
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
      if (r.offline) {
        // Without a connection an automatic attempt stays quiet.
        if (!auto) toast(t("toast.offline"), "info");
        return;
      }
      synced(taken);
      report(r, auto);
    } catch (e) {
      toast(t("toast.syncFailed", { error: String(e) }), "error");
    } finally {
      syncing = false;
      await refresh();
      // Changes made while it ran go out with the next one.
      if (changes.changed > 0 && (android || pending === 0)) syncSoon();
    }
  }

  function report(r: SyncResult, auto: boolean) {
    lastSync = new Date();
    const parts = [
      r.received && t("toast.received", { n: r.received }),
      r.pushed && t("toast.pushed", { n: r.pushed }),
      r.merged && t("toast.merged", { n: r.merged }),
      r.calendar_written + r.calendar_removed && t("toast.calendarUpdated", { n: r.calendar_written + r.calendar_removed }),
    ].filter(Boolean);
    if (!auto || parts.length) toast(parts.length ? t("toast.synced", { parts: parts.join(", ") }) : t("toast.upToDate"), "ok");
    for (const s of r.skipped) toast(t("toast.notSent", { what: s }), "error");
    lateDays = new Set(r.at_risk.map(([day]) => day));
    for (const [day, account, min] of r.at_risk)
      toast(t("toast.dayAtRisk", { day: fmtDayMonth(parseDay(day)), account, time: fmtMinutes(min) }), "error");
  }

  // The background sync (every 10 minutes, in Rust): the same report, an error
  // only once until it changes.
  let lastAutoError = "";
  function onAutoSynced(s: { result: SyncResult | null; error: string | null }) {
    void loadContext();
    if (s.result) {
      lastAutoError = "";
      report(s.result, true);
    } else if (s.error && s.error !== lastAutoError && pending === 0 && status?.ready !== false) {
      // (With changes waiting for review it cannot sync; the badge says so.)
      lastAutoError = s.error;
      toast(t("toast.syncFailed", { error: s.error }), "error");
    }
    void refresh();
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
    if (item.kind === "block" && !item.task_uid) {
      focusAll = false;
      selected = { item, x: Math.min(rect.right + 8, window.innerWidth - 340), y: Math.min(rect.top, window.innerHeight - 320) };
      return;
    }
    if (item.kind === "block" && item.task_uid) {
      const t = taskOf(tasks, item.task_uid);
      if (t) {
        editing = t;
        return;
      }
    }
    if (item.kind === "state") {
      const st = states.find((s) => s.uid === item.uid);
      if (st) editState(st);
      return;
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

  /** Handed over by another app: a new task or event, once the folder is open. */
  let shared = $state<Shared | null>(null);
  $effect(() => {
    if (!shared || !status?.open) return;
    const s = shared;
    shared = null;
    if (s.kind === "mail") {
      void openReview();
      return;
    }
    if (s.kind === "task") {
      editing = { ...emptyTask(), title: s.title, notes: s.notes };
      return;
    }
    // Android gives whole days as midnight UTC; the editor wants local midnights.
    const day = (ms: number) => {
      const d = new Date(ms);
      return new Date(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate());
    };
    const begin = s.start == null ? new Date(Math.ceil(Date.now() / 1_800_000) * 1_800_000) : s.all_day ? day(s.start) : new Date(s.start);
    const ev = { ...emptyEvent(begin, s.all_day), title: s.title, notes: s.notes, location: s.location };
    if (s.end != null) {
      const end = s.all_day ? day(s.end) : new Date(s.end);
      if (end > begin) ev.end = end.toISOString();
    }
    editingEvent = ev;
  });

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
    // Passed focus time: say what was worked on then.
    if (item.kind === "block" && !item.task_uid) return selectItem(item, anchor);
    if (item.kind === "block" && item.task_uid) return finishTask({ uid: item.task_uid, title: item.title }, anchor, item.uid);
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

  // ---- This device: ring or stay quiet ------------------------------------------
  let deviceRings = $state(true);
  async function setDeviceRings(ring: boolean) {
    try {
      await api.setDeviceAlerts(ring);
      deviceRings = ring;
      if (!ring) stopRing();
      toast(t(ring ? "device.ringOn" : "device.ringOff"), "ok");
    } catch (e) {
      toast(String(e), "error");
    }
  }

  // ---- Context calendars -------------------------------------------------------
  let contextCals = $state<ContextCalendar[]>([]);
  /** Picking a shared calendar: the account it is read through, and what it offers. */
  let newContext = $state<{ account: AccountName; choices: CalendarChoice[] | null } | null>(null);
  let addingContext = $state<string | null>(null);
  const contextAccounts = $derived((status?.accounts ?? []).filter((a) => a.email && !a.expired && !a.group));
  async function loadContext() {
    try {
      contextCals = await api.contextCalendars();
    } catch {
      /* the folder is busy; next time */
    }
  }
  async function pickContextAccount(account: AccountName) {
    newContext = { account, choices: null };
    try {
      const choices = await api.contextChoices(account);
      if (newContext?.account === account) newContext = { account, choices };
    } catch (e) {
      toast(String(e), "error");
      newContext = null;
    }
  }
  async function addContext(c: CalendarChoice) {
    if (!newContext) return;
    addingContext = c.id;
    try {
      await api.addContextCalendar(newContext.account, c.id, c.name);
      toast(t("ctx.added", { name: c.name }), "ok");
    } catch (e) {
      toast(String(e), "error");
    } finally {
      addingContext = null;
      await loadContext();
    }
  }
  async function removeContext(c: ContextCalendar) {
    if (!(await ask(t("ctx.removeTitle"), t("ctx.removeText", { name: c.name }), t("common.remove"), true))) return;
    try {
      await api.removeContextCalendar(c.id);
    } catch (e) {
      toast(String(e), "error");
    } finally {
      await loadContext();
    }
  }

  // ---- Committing, following up, states, groups, alarms ----------------------

  /** The tasks committed to the day of `d` (for a focus block). */
  const tasksOn = (d: Date) => openTasks.filter((x) => x.day === dayKey(d));
  /** In the focus block's dialog: also the tasks not meant for its day. */
  let focusAll = $state(false);
  /** Picks a task for a focus block (commits it to the block's day and the block), or takes it out again. */
  async function pickForBlock(item: CalItem, task: TaskDto, on: boolean) {
    const day = startOfDay(new Date(item.start));
    await commit(task, day, on ? item.uid : null);
  }

  async function commit(task: TaskDto, day: Date | null, block: string | null = null) {
    commitMenu = null;
    try {
      // For a routine: only this occurrence moves.
      await api.commitTask(task.work_uid, day ? dayKey(day) : null, block);
      toast(day ? t("toast.committed", { title: task.title, day: fmtDay(day) }) : t("toast.uncommitted", { title: task.title }), "ok");
    } catch (e) {
      toast(String(e), "error");
    } finally {
      await refresh();
    }
  }

  function commitDrop(uid: string, day: Date, block: string | null) {
    const task = tasks.find((x) => x.work_uid === uid) ?? tasks.find((x) => x.uid === uid);
    if (task) void commit(task, day, task.repeat ? null : block);
  }

  async function confirmFocus(item: CalItem, task: TaskDto, done: boolean) {
    selected = null;
    try {
      await api.confirmBlock(item.uid, task.work_uid, done);
      toast(t("toast.confirmed"), "ok");
    } catch (e) {
      toast(String(e), "error");
    } finally {
      await refresh();
    }
  }

  function startLog(task: TaskDto) {
    const end = new Date(Math.floor(Date.now() / 900_000) * 900_000);
    const day = task.day ? parseDay(task.day) : null;
    // Something that was meant for a past day most likely happened in its evening.
    const to = day && day < startOfDay(new Date()) ? new Date(day.getFullYear(), day.getMonth(), day.getDate(), 18) : end;
    const from = new Date(to.getTime() - Math.min(task.duration_min, 120) * 60_000);
    logging = { task, from: toLocalInput(from.toISOString()), to: toLocalInput(to.toISOString()), done: false };
  }

  async function saveLog() {
    if (!logging) return;
    const { task, from, to, done } = logging;
    try {
      await api.logWork(task.work_uid, new Date(fromLocalInput(from)!), new Date(fromLocalInput(to)!), done);
      logging = null;
      toast(t("toast.logged"), "ok");
    } catch (e) {
      toast(String(e), "error");
    } finally {
      await refresh();
    }
  }

  function startSplit(task: TaskDto) {
    const half = Math.max(15, Math.round(task.duration_min / 2 / 15) * 15);
    splitting = { task, steps: [{ title: "", min: half }, { title: "", min: half }] };
  }

  async function saveSplit() {
    if (!splitting) return;
    const steps = splitting.steps.filter((x) => x.title.trim()).map((x) => [x.title.trim(), x.min] as [string, number]);
    try {
      await api.splitTask(splitting.task.uid, steps);
      toast(t("toast.split", { n: steps.length }), "ok");
      splitting = null;
    } catch (e) {
      toast(String(e), "error");
    } finally {
      await refresh();
    }
  }

  /** A stored rule as the suggestion it matches (same text as the choice), else as it is. */
  function suggestedRule(rrule: string | null | undefined, start: Date): string {
    if (!rrule) return "";
    const id = matchSuggestion(rrule, start);
    return suggestions(start).find((o) => o.id === id)?.rrule ?? rrule;
  }

  function editState(item: StateDto | null) {
    const now = new Date();
    const it: StateDto = item ?? { uid: "", title: "", notes: "", start: startOfDay(now).toISOString(), end: null, rules: [] };
    const focusMax = it.rules.find((r) => r.startsWith("focusmax="));
    const mins = focusMax ? /PT(?:(\d+)H)?(?:(\d+)M)?/.exec(focusMax.slice(9)) : null;
    stateEdit = {
      item: { ...it },
      from: toLocalInput(it.start),
      until: toLocalInput(it.end),
      repeat: suggestedRule(it.repeat, new Date(it.start)),
      noFocus: it.rules.includes("nofocus"),
      focusMax: mins ? String(Number(mins[1] ?? 0) * 60 + Number(mins[2] ?? 0)) : "",
      paused: it.rules.filter((r) => r.startsWith("pause=")).map((r) => r.slice(6)),
    };
  }

  async function saveState() {
    if (!stateEdit) return;
    const e = stateEdit;
    // Rules the form does not show (learned by the assistant) stay as they are.
    const kept = e.item.rules.filter((r) => !r.startsWith("pause=") && r !== "nofocus" && !r.startsWith("focusmax="));
    const rules = [
      ...kept,
      ...e.paused.map((uid) => `pause=${uid}`),
      ...(e.noFocus ? ["nofocus"] : []),
      ...(Number(e.focusMax) > 0 ? [`focusmax=PT${Math.round(Number(e.focusMax))}M`] : []),
    ];
    try {
      await api.saveState({ ...e.item, start: fromLocalInput(e.from) ?? e.item.start, end: fromLocalInput(e.until), repeat: e.repeat || null, rules });
      stateEdit = null;
      toast(t("toast.stateSaved"), "ok");
    } catch (err) {
      toast(String(err), "error");
    } finally {
      await refresh();
    }
  }

  async function deleteState(item: StateDto) {
    if (!(await ask(t("state.deleteTitle"), t("state.deleteConfirm", { title: item.title }), t("common.delete"), true))) return;
    try {
      await api.deleteState(item.uid);
      stateEdit = null;
    } catch (e) {
      toast(String(e), "error");
    } finally {
      await refresh();
    }
  }

  /** Sharing as a group: first choose the calendar shared with the group at
   *  Google (it holds the group's data), then the group key is made for it. */
  async function makeGroup(account: AccountName) {
    if (!(await ask(t("side.makeGroup"), t("side.makeGroupConfirm", { account: accountName(account) }), t("side.makeGroupNext")))) return;
    picking = null;
    await pickCalendar(account, true);
  }

  async function finishGroup(account: AccountName, choice: CalendarChoice) {
    picking = null;
    try {
      await api.setCalendar(account, choice);
      await api.makeGroup(account);
      toast(t("group.made", { account: accountName(account) }), "ok");
      await refresh();
      await sync(true);
    } catch (e) {
      toast(String(e), "error");
      await refresh();
    }
  }

  async function invite(account: AccountName) {
    try {
      const inv = await api.groupInvite(account);
      groupDialog = { kind: "invite", account, code: inv.code, check: inv.check };
    } catch (e) {
      toast(String(e), "error");
    }
  }

  async function joinGroup() {
    if (!groupDialog) return;
    try {
      const check = await api.groupJoin(groupDialog.account, groupDialog.code);
      groupDialog = { ...groupDialog, check };
      toast(t("group.joined", { check }), "ok");
      await refresh();
    } catch (e) {
      toast(String(e), "error");
    }
  }

  async function rotateGroup(account: AccountName) {
    if (!(await ask(t("side.rotateGroup"), t("side.rotateGroupConfirm", { account: accountName(account) }), t("side.rotateGroup"), true))) return;
    try {
      await api.rotateGroupKey(account);
      toast(t("group.rotated"), "ok");
    } catch (e) {
      toast(String(e), "error");
    }
  }

  async function rotateOwnKey() {
    if (!(await ask(t("key.rotateTitle"), t("key.rotateConfirm"), t("key.rotateOk"), true))) return;
    rotating = true;
    try {
      keyDialog = { kind: "code", value: await api.rotateOwnKey() };
      // Everything is sealed anew with the new key right away, not at some later sync.
      await sync(true);
      toast(t("key.rotated"), "ok");
    } catch (e) {
      toast(String(e), "error");
    } finally {
      rotating = false;
    }
  }

  async function rekey() {
    if (!keyDialog) return;
    try {
      await api.rekey(keyDialog.value);
      keyDialog = null;
      toast(t("key.rekeyDone"), "ok");
      await sync(true);
    } catch (e) {
      toast(String(e), "error");
    }
  }

  // Loud until acted on: like a call. Once Rust rings (and brings the window to
  // the front), the app rings louder and louder and does not stop until every
  // alarm is answered (Rust sends "ring" 0). "Silence" pauses the sound; Rust
  // rings again five minutes later if nothing was answered.
  let alarmsJson = "";
  function setAlarms(next: Alarms) {
    const json = JSON.stringify(next);
    [alarmsJson, alarms] = [json, next];
    if (next.reminders.length === 0 && next.free_window === null && next.overrun === null) stopRing();
  }

  /** One ring (two tones), then a pause: every `RING_EVERY_S` seconds. */
  const RING_EVERY_S = 3;
  let ringing = $state(false);
  let ringCtx: AudioContext | null = null;
  let ringTimer: ReturnType<typeof setInterval> | undefined;
  function startRing() {
    // Already ringing: it goes on (and keeps getting louder), no fresh start.
    if (ringing) return;
    try {
      const ctx = new AudioContext();
      ringCtx = ctx;
      ringing = true;
      let i = 0;
      // Every ring a bit louder, up to a ceiling; scheduled ring by ring, endlessly.
      const ringOnce = () => {
        const at = ctx.currentTime + 0.05;
        const vol = Math.min(0.9, 0.08 * Math.pow(1.35, i++));
        for (let k = 0; k < 10; k++) {
          const o = ctx.createOscillator();
          const g = ctx.createGain();
          o.type = "square";
          o.frequency.value = k % 2 ? 988 : 784;
          const t0 = at + k * 0.1;
          g.gain.setValueAtTime(0.0001, t0);
          g.gain.exponentialRampToValueAtTime(vol, t0 + 0.01);
          g.gain.exponentialRampToValueAtTime(0.0001, t0 + 0.09);
          o.connect(g).connect(ctx.destination);
          o.start(t0);
          o.stop(t0 + 0.1);
        }
      };
      ringOnce();
      ringTimer = setInterval(ringOnce, RING_EVERY_S * 1000);
    } catch {
      ringing = false;
      /* no audio: the notification, the window and the bar remain */
    }
  }
  function stopRing() {
    clearInterval(ringTimer);
    ringing = false;
    const ctx = ringCtx;
    ringCtx = null;
    void ctx?.close().catch(() => {});
  }

  /** Acknowledges reminders; it keeps ringing while anything else alerts. */
  async function ack(...which: { task_uid: string; key: string }[]) {
    try {
      for (const a of which) await api.ackReminder(a.task_uid, a.key);
      setAlarms(await api.alarms());
    } catch (e) {
      toast(String(e), "error");
    }
  }

  /** A task past its estimate: more time (the estimate follows), or quiet for this run. */
  async function overrunMore(minutes: number | null) {
    const o = alarms.overrun;
    if (!o) return;
    stopRing();
    try {
      if (minutes === null) await api.muteOverrun();
      else await api.extendOverrun(o.task_uid, minutes);
      setAlarms(await api.alarms());
    } catch (e) {
      toast(String(e), "error");
    } finally {
      await refresh();
    }
  }

  /** "Take a break": the free window becomes a free-time event, so it is quiet. */
  function takeBreak() {
    if (!alarms.free_window) return;
    const ev = emptyEvent(new Date(), false);
    ev.title = t("alarm.breakTitle");
    ev.end = alarms.free_window[1];
    editingEvent = ev;
  }

  function planDay() {
    planChat = true;
    openPanel("chat");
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

  /** Address book suggestions on/off. On: the provider asks for read access (incremental consent). */
  async function toggleContacts(account: AccountName, on: boolean) {
    try {
      if (on) {
        loggingIn = account;
        toast(t("toast.browserOpens"), "info");
        if (!(await api.enableContacts(account))) toast(t("people.contactsDenied"), "error");
      } else {
        await api.disableContacts(account);
      }
      await refresh();
    } catch (e) {
      toast(String(e), "error");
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

  async function pickCalendar(account: AccountName, forGroup = false) {
    if (picking?.account === account && !forGroup) {
      picking = null;
      return;
    }
    picking = { account, choices: null, forGroup };
    try {
      const choices = await api.calendars(account);
      if (picking?.account === account) picking = { account, choices, forGroup };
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
    if (!(await ask(t("side.removeTitle"), t("side.removeConfirm", { account: accountName(account) }), t("side.removeOk"), true))) return;
    try {
      const { warning, notice } = await api.removeAccount(account);
      toast(t("toast.accountRemoved", { account: accountName(account) }), "ok");
      if (warning) toast(t("toast.cleanupFailed", { error: warning }), "error");
      // Sent invitations that Kaboome lets go of: shown as long as an error, to be read.
      if (notice) toast(notice, "error");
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
    if (e.key === "Escape" && asking) return answer(false);
    if (e.key === "Escape" && updates.asking) return void cancelPermission();
    if (e.key === "Escape" && searching) {
      searching = null;
      return;
    }
    if (e.key === "Escape") {
      selected = null;
      showSide = false;
      deviceCode = null;
      viewingEvent = null;
    }
    if (asking || editing || editingEvent || viewingEvent || showReview || deviceCode || (e.target as HTMLElement).closest("input, textarea, select")) return;
    if (e.key === "t") goToday();
    if (e.key === "ArrowLeft" || e.key === "j") move(-1);
    if (e.key === "ArrowRight" || e.key === "k") move(1);
    if (e.key === "c" || e.key === "e") {
      // The editor takes the focus at once: the key must not land in its title.
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      e.preventDefault();
      if (e.key === "c") editing = emptyTask();
      else newEvent();
    }
    if (e.key === "a") {
      e.preventDefault();
      togglePanel("chat");
    }
    if (e.key === "/" || (e.key === "f" && (e.metaKey || e.ctrlKey))) {
      e.preventDefault();
      searching ??= { query: "", hits: [], busy: false };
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
    [!!asking, updates.asking, !!searching, showSide, !!selected, showReview, editorHint, !!clientSetup, !!deviceCode, !!viewingEvent, !!editing, !!editingEvent].filter(Boolean)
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
    if (asking) answer(false);
    else if (updates.asking) void cancelPermission();
    else if (searching) searching = null;
    else if (editingEvent) editingEvent = null;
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
    const mq = window.matchMedia("(max-width: 760px)");
    const onNarrow = () => (narrow = mq.matches);
    mq.addEventListener("change", onNarrow);
    api.hasEditor().then((h) => (hasEditor = h));
    void loadContext();
    api.deviceAlerts().then((r) => (deviceRings = r)).catch(() => {});
    // Deep links: one that started the app, and those arriving while it runs.
    api.takePendingRef().then((r) => {
      if (r) openRef(r);
    });
    const unlisten = listen<string>("open-ref", (e) => {
      api.takePendingRef();
      openRef(e.payload);
    });
    api.takePendingShare().then((s) => s && (shared = s));
    const unlistenShare = listen<Shared>("share", (e) => {
      api.takePendingShare();
      shared = e.payload;
    });
    const unlistenAlarms = listen<Alarms>("alarms", (e) => setAlarms(e.payload));
    const unlistenRing = listen<number>("ring", (e) => (e.payload > 0 ? startRing() : stopRing()));
    // Folder edits by a harness only show up as a pending count; poll for them.
    const poll = setInterval(refresh, 15_000);
    const tick = setInterval(() => (clock = Date.now()), 30_000);
    const unlistenSynced = listen<{ result: SyncResult | null; error: string | null }>("synced", (e) => onAutoSynced(e.payload));
    const unlistenRunning = listen<boolean>("sync-running", (e) => (bgSyncing = e.payload));
    // Back in front (a phone waking up): sync right away if one is due.
    const unwatchUpdates = watchUpdates();
    void resumeUpdate();
    const focus = () => {
      void resumeUpdate();
      void api.syncIfDue();
      void refresh();
    };
    const visible = () => {
      if (document.visibilityState === "visible") focus();
    };
    window.addEventListener("focus", focus);
    document.addEventListener("visibilitychange", visible);
    return () => {
      clearInterval(poll);
      clearInterval(tick);
      window.removeEventListener("focus", focus);
      document.removeEventListener("visibilitychange", visible);
      unwatchUpdates();
      unlistenSynced.then((f) => f());
      unlistenRunning.then((f) => f());
      mq.removeEventListener("change", onNarrow);
      unlisten.then((f) => f());
      unlistenShare.then((f) => f());
      unlistenAlarms.then((f) => f());
      unlistenRing.then((f) => f());
      stopRing();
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

    <button class="icon-btn" class:on={!!searching} onclick={() => (searching = searching ? null : { query: "", hits: [], busy: false })} aria-label={t("search.open")} title={t("search.openKey")}>🔍</button>
    <div class="panels" role="group" aria-label={t("panels.label")}>
      <button class="btn" class:on={show.tasks} onclick={() => togglePanel("tasks")} aria-pressed={show.tasks} aria-label={t("panels.tasks")} title={t("panels.tasks")}>
        <span aria-hidden="true">☑</span><span class="label" aria-hidden="true">{t("panels.tasks")}</span>
      </button>
      <button class="btn" class:on={show.calendar} onclick={() => togglePanel("calendar")} aria-pressed={show.calendar} aria-label={t("panels.calendar")} title={t("panels.calendar")}>
        <span aria-hidden="true">▦</span><span class="label" aria-hidden="true">{t("panels.calendar")}</span>
      </button>
      {#if hasEditor}
        <button class="btn" class:on={show.chat} onclick={() => togglePanel("chat")} aria-pressed={show.chat} aria-label={t("header.assistant")} title={t("header.assistantKey")}>
          <span aria-hidden="true">✦</span><span class="label" aria-hidden="true">{t("header.assistant")}</span>
        </button>
      {/if}
    </div>
    {#if hasEditor}
      <button class="btn wide" onclick={planDay} disabled={!status?.open} title={t("side.planDay")}>
        <span class="label">{t("side.planDay")}</span>
      </button>
    {:else if android && status?.open}
      <button class="btn" class:attention={invitations.length > 0} onclick={openReview} aria-label={t("invite.title")}>
        ✉{#if invitations.length > 0}<span class="badge">{invitations.length}</span>{/if}
      </button>
    {/if}
    {#if hasEditor}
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
      aria-busy={syncing || bgSyncing}
      aria-label={syncing ? t("header.syncing") : t("header.syncLabel")}
    >
      <span class:spin={syncing || bgSyncing} aria-hidden="true">⟳</span>
      <span class="label" aria-hidden="true">{syncing ? t("header.syncing") : t("header.sync")}</span>
      {#if changes.changed + changes.waiting > 0}
        <span class="badge" title={tn("header.unsynced", changes.changed + changes.waiting)} aria-hidden="true">{changes.changed + changes.waiting}</span>
      {/if}
    </button>
  </header>

  {#if alarms.free_window || alarms.reminders.length || alarms.overrun}
    <div class="alarms" role="alert">
      {#if ringing}
        <div class="alarm ringing">
          <strong>📞 {t("alarm.ringing")}</strong>
          <button class="btn small" onclick={stopRing}>{t("alarm.silence")}</button>
        </div>
      {/if}
      {#if alarms.free_window}
        {@const today = tasksOn(new Date(clock))}
        <div class="alarm free">
          <strong>⏰ {t("alarm.freeTitle", { time: fmtTime(new Date(alarms.free_window[1])) })}</strong>
          <span>{t("alarm.freeBody")}</span>
          <span class="picks">
            {#each today.slice(0, 4) as task (task.work_uid)}
              <button class="btn small primary" onclick={(e) => startTask({ uid: task.work_uid, title: task.title }, (e.currentTarget as HTMLElement).getBoundingClientRect())}>▶ {task.title}</button>
            {:else}
              <span class="muted">{t("alarm.nothingToday")}</span>
            {/each}
            <button class="btn small" onclick={takeBreak}>{t("alarm.freeTime")}</button>
          </span>
        </div>
      {/if}
      {#if alarms.overrun}
        {@const o = alarms.overrun}
        <div class="alarm">
          <strong>⏱ {o.task}</strong>
          <span>{t("alarm.overrunBody", { mins: o.estimate_min })}</span>
          <span class="picks">
            <!-- svelte-ignore a11y_autofocus -->
            <button class="btn small primary" autofocus onclick={() => overrunMore(5)}>{t("alarm.more5")}</button>
            <button class="btn small" onclick={() => overrunMore(15)}>{t("alarm.more15")}</button>
            <button class="btn small" onclick={(e) => finishTask({ uid: o.task_uid, title: o.task }, (e.currentTarget as HTMLElement).getBoundingClientRect())}>✓ {t("alarm.overrunDone")}</button>
            <button class="btn small" onclick={() => overrunMore(null)}>{t("alarm.mute")}</button>
          </span>
        </div>
      {/if}
      {#each alarms.reminders as a (a.task_uid + a.key + a.at)}
        <div class="alarm">
          <strong>🔔 {a.task}</strong>
          <span>{a.text}</span>
          <button class="btn small primary" onclick={() => ack(a)} aria-label={t("alarm.ackLabel", { text: a.text })}>{t("alarm.ack")}</button>
        </div>
      {/each}
      {#if alarms.reminders.length > 1}
        <div class="alarm">
          <button class="btn small primary" onclick={() => ack(...alarms.reminders)}>{t("alarm.ackAll", { n: alarms.reminders.length })}</button>
        </div>
      {/if}
    </div>
  {/if}

  <UpdateBanner />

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

      <section aria-labelledby="theme-title">
        <h3 id="theme-title">{t("theme.title")}</h3>
        <div class="views" role="radiogroup" aria-labelledby="theme-title">
          {#each THEMES as x (x)}
            <button role="radio" aria-checked={theme.choice === x} class:on={theme.choice === x} onclick={() => theme.set(x)}>{t(`theme.${x}`)}</button>
          {/each}
        </div>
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
                  {accountName(a.account)}{#if a.group} <span class="chip">👥 {t("side.group")}</span>{/if}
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
              {#if a.email && status?.backend !== "Mock"}
                <label class="contacts" title={t(a.provider === "outlook" ? "people.contactsHintOutlook" : "people.contactsHintGoogle")}>
                  <input
                    type="checkbox"
                    checked={a.contacts}
                    disabled={loggingIn !== null}
                    onchange={(ev) => toggleContacts(a.account, (ev.target as HTMLInputElement).checked)}
                  />
                  {t("people.contacts")}
                </label>
              {/if}
              {#if !a.private && a.provider === "google" && (a.email || status?.backend === "Mock")}
                <!-- Own row under the calendar choice, so it never crowds the name. -->
                <div class="grp" role="group" aria-label={t("side.groupFor", { account: accountName(a.account) })}>
                  {#if a.group}
                    <button class="link small" onclick={() => invite(a.account)}>{t("side.invite")}</button>
                    <button class="link small" onclick={() => rotateGroup(a.account)}>{t("side.rotateGroup")}</button>
                  {:else}
                    <button class="link small" onclick={() => makeGroup(a.account)}>{t("side.makeGroup")}</button>
                    <button class="link small" onclick={() => (groupDialog = { kind: "join", account: a.account, code: "", check: "" })}>{t("side.join")}</button>
                  {/if}
                </div>
              {/if}
            </li>
            {#if picking?.account === a.account}
              <li class="choices" id="calendars-{a.account}">
                {#if picking.choices === null}
                  <span class="muted" role="status">{t("side.loadingCalendars")}</span>
                {:else if picking.forGroup}
                  <fieldset>
                    <legend>{t("side.groupCalendarFor", { account: accountName(a.account) })}</legend>
                    {#each picking.choices.filter((c) => !c.primary) as c (c.id)}
                      <label>
                        <input type="radio" name="gcal-{a.account}" onchange={() => finishGroup(a.account, c)} />
                        {c.name}
                      </label>
                    {:else}
                      <p class="muted">{t("side.noSharedCalendar")}</p>
                    {/each}
                  </fieldset>
                  <p class="muted">{t("side.groupCalendarHint")}</p>
                  <button class="link small" onclick={() => (picking = null)}>{t("common.cancel")}</button>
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
          {#if status?.open}
            <!-- States (sick, away, kids at home …) are a calendar of their own. -->
            <li class="acc">
              <input type="checkbox" id="show-{STATES}" checked={!hidden[STATES]} onchange={() => (hidden[STATES] = !hidden[STATES])} />
              <label for="show-{STATES}">
                <i class="dot" style={accountStyle(STATES)} aria-hidden="true"></i>
                <span>
                  {t("side.states")}
                  <small>{activeStates.length ? t("side.statesNow", { names: activeStates.join(", ") }) : t("side.statesHint")}</small>
                </span>
              </label>
              <div class="acts">
                <button class="link small" onclick={() => editState(null)} aria-label={t("side.addState")} title={t("side.addState")}>+</button>
              </div>
            </li>
          {/if}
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
        {#if status?.open}
          <h4 class="cat">{t("ctx.title")}</h4>
          <p class="muted ctx-hint">{t("ctx.hint")}</p>
          <ul class="ctxlist">
            {#each contextCals as c (c.id)}
              <li>
                <span class="ctxname" title={c.fetched ? t("ctx.fetched", { when: new Date(c.fetched).toLocaleString() }) : ""}>📎 {c.name}</span>
                {#if c.error}<span class="warn" title={c.error}>⚠</span>{/if}
                <button class="link small" onclick={() => removeContext(c)} aria-label={t("ctx.remove", { name: c.name })}>✕</button>
              </li>
            {/each}
          </ul>
          {#if newContext}
            <div class="ctxpick">
              {#if contextAccounts.length > 1}
                <select value={newContext.account} onchange={(e) => pickContextAccount((e.currentTarget as HTMLSelectElement).value)} aria-label={t("ctx.account")}>
                  {#each contextAccounts as a (a.account)}<option value={a.account}>{a.name}</option>{/each}
                </select>
              {/if}
              {#if newContext.choices === null}
                <p class="muted">…</p>
              {:else if newContext.choices.length === 0}
                <p class="muted">{t("ctx.none")}</p>
              {:else}
                <ul class="ctxlist">
                  {#each newContext.choices as c (c.id)}
                    {@const taken = contextCals.some((x) => x.account === newContext?.account && x.calendar === c.id)}
                    <li>
                      <span class="ctxname">{c.name}</span>
                      {#if taken}<span class="muted">✓</span>{:else}
                        <button class="link small" disabled={addingContext !== null} onclick={() => addContext(c)}>{addingContext === c.id ? "…" : "+ " + t("side.add")}</button>
                      {/if}
                    </li>
                  {/each}
                </ul>
              {/if}
              <button class="link small" type="button" onclick={() => (newContext = null)}>{t("common.close")}</button>
            </div>
          {:else if contextAccounts.length}
            <button class="link small" onclick={() => pickContextAccount(contextAccounts[0].account)}>+ {t("ctx.add")}</button>
          {/if}
        {/if}
        <div class="legend" aria-label={t("side.legend")}>
          <span><i class="sw block-focus" aria-hidden="true"></i>{t("side.legendFocus")}</span>
          <span><i class="sw block-worked" aria-hidden="true"></i>✅ {t("side.taskWorked")}</span>
          <span><i class="sw block-missed" aria-hidden="true"></i>{t("side.taskMissed")}</span>
        </div>
      </section>

      <UpdateSettings onResult={toast} />

      <footer class="muted">
        {#if status?.open}
          <label class="devring" title={t("device.ringHint")}>
            <input type="checkbox" checked={deviceRings} onchange={(e) => setDeviceRings((e.currentTarget as HTMLInputElement).checked)} />
            {deviceRings ? "🔔" : "🔕"} {t("device.ring")}
          </label>
          <br />
          <button class="link" onclick={showDeviceCode}>{t("side.addDevice")}</button>
          <br />
          <button class="link" onclick={rotateOwnKey} disabled={rotating}>{t("side.rotateOwn")}</button>
          <br />
          <button class="link" onclick={() => (keyDialog = { kind: "rekey", value: "" })}>{t("side.rekey")}</button>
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

    {#if show.tasks && status?.open}
      <section class="panel tasklist" class:fill={!show.calendar && !show.chat} aria-labelledby="tasks-title">
        <div class="panel-head">
          <h3 id="tasks-title">{t("side.tasks")} <span class="count">{openTasks.length}</span></h3>
          <button class="btn small" onclick={() => (editing = emptyTask())} disabled={!status?.open} title={t("side.newTaskKey")}>＋ {t("side.newTask")}</button>
        </div>
        {#if openTasks.length === 0}
          <p class="muted">{t("side.noTasks")} <kbd>c</kbd>.</p>
        {/if}
        <div class="listmode" role="group" aria-label={t("side.listMode")}>
          <button class="btn small" class:primary={listMode === "days"} aria-pressed={listMode === "days"} onclick={() => (listMode = "days")}>{t("side.byDay")}</button>
          <button class="btn small" class:primary={listMode === "categories"} aria-pressed={listMode === "categories"} onclick={() => (listMode = "categories")}>{t("side.byCategory")}</button>
        </div>
        <p class="muted hint-line">{t("side.dragHint")}</p>
        <div class="cats" class:days={listMode === "days"}>
        {#each taskGroups as g, gi (g.key)}
          {#if listMode === "days" && gi > 0}<hr class="dayrule" />{/if}
          <div
            class="catgroup"
            class:drop={dropTarget === g.key}
            role="list"
            aria-label={g.label}
            ondragover={(e) => {
              if (listMode !== "days" || !e.dataTransfer?.types.includes("text/x-kaboome-task")) return;
              e.preventDefault();
              dropTarget = g.key;
            }}
            ondragleave={() => (dropTarget = null)}
            ondrop={(e) => listMode === "days" && dropOnGroup(e, g)}
          >
          <h4 class="cat">{#if g.group}<span aria-hidden="true">👥 </span>{/if}{g.label} <span class="count">{g.tasks.length}</span></h4>
          {#if listMode === "days" && g.tasks.length === 0}<p class="muted empty-day">{t("side.nothingYet")}</p>{/if}
          <ul class="tasks">
            {#each g.tasks as task (task.work_uid)}
              <li
                class:late={task.notice === "overdue" || task.notice === "dayAfterDue"}
                class:running={!!task.running_since}
                class:other={task.taken_by_other}
                draggable="true"
                ondragstart={(e) => {
                  e.dataTransfer?.setData("text/x-kaboome-task", task.work_uid);
                  if (e.dataTransfer) e.dataTransfer.effectAllowed = "move";
                }}
              >
                <input
                  type="checkbox"
                  checked={task.done}
                  onchange={(e) => toggleDone(task, (e.currentTarget as HTMLElement).getBoundingClientRect())}
                  aria-label={t("side.taskDone", { title: task.title })}
                />
                <button class="task" onclick={() => (editing = task)} aria-label={t("side.editTask", { title: task.title })}>
                  <span class="tt">
                    {#if prioLabel(task.priority)}<span class="prio p{prioLabel(task.priority)}">{prioLabel(task.priority)}</span>{/if}
                    {task.title}
                  </span>
                  <span class="meta">
                    <i class="dot {task.account}"></i>
                    {#if task.repeat}↻ {/if}{fmtMinutes(task.duration_min)}
                    {#if task.due && !task.repeat}· {t("side.due", { date: fmtDayMonth(new Date(task.due)) })}{/if}
                    {#if task.running_since}· <b class="run">{t("work.running", { time: fmtMinutes(runningMin(task)) })}</b>{/if}
                    {#if task.worked_min > 0 && !task.running_since}· {t("work.worked", { time: fmtMinutes(task.worked_min) })}{/if}
                    {#if task.taken_by_other}· {t("side.takenByOther")}{/if}
                    {#if task.notice === "noDay"}· <b class="warn">{t("side.noticeNoDay")}</b>{/if}
                    {#if task.notice === "dayAfterDue"}· <b>{t("side.noticeDayAfterDue")}</b>{/if}
                    {#if task.notice === "overdue"}· <b>{t("side.noticeOverdue")}</b>{/if}
                  </span>
                </button>
                <button
                  class="daychip"
                  class:set={task.repeat ? !!task.moved : !!task.day}
                  onclick={() => (commitMenu = commitMenu === task.work_uid ? null : task.work_uid)}
                  aria-expanded={commitMenu === task.work_uid}
                  aria-label={t("side.commit", { title: task.title })}
                  title={t("side.commit", { title: task.title })}
                >📌 {task.day && (listMode === "categories" || task.moved || !["today", "tomorrow"].includes(g.key)) ? fmtDay(parseDay(task.day)) : ""}</button>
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
                {#if commitMenu === task.work_uid}
                  <div class="daymenu" role="group" aria-label={t("side.commit", { title: task.title })}>
                    {#each nextDays as d (d.getTime())}
                      <button class="btn small" class:primary={task.day === dayKey(d)} onclick={() => commit(task, d)}>{fmtDay(d)}</button>
                    {/each}
                    {#if task.repeat ? task.moved : task.day}<button class="link small" onclick={() => commit(task, null)}>{t(task.repeat ? "side.unmove" : "side.uncommit")}</button>{/if}
                  </div>
                {/if}
                {#if task.notice === "overdue"}
                  <div class="followup">
                    <button class="btn small" onclick={() => startLog(task)}>{t("side.log")}</button>
                    <button class="btn small" onclick={() => startSplit(task)}>{t("side.split")}</button>
                  </div>
                {/if}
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
              </li>
            {/each}
          </ul>
          </div>
        {/each}
        </div>
      </section>

    {/if}

    {#if show.calendar}
    <main class="cal" aria-label={t("main.calendar")}>
      {#if onboarding}
        <Setup
          start={setupStart}
          onDone={async () => {
            onboarding = false;
            await refresh();
            if (status?.ready) void sync(true);
          }}
        />
      {:else if status && !status.open}
        <div class="setup">
          <h2>{t("main.cannotOpen")}</h2>
          <p>{status.error}</p>
          <p class="path">{status.dir}</p>
        </div>
      {:else}
        {#if status && !status.ready}
          <div class="connect-banner" role="status">
            <span>{t("banner.notConnected")}</span>
            <button class="btn small primary" onclick={openConnect}>{t("banner.connect")}</button>
          </div>
        {/if}
        <div class="calview">
        <view.component
          {start}
          days={view.days}
          items={visible}
          {tasks}
          {lateDays}
          {highlight}
          onSelect={selectItem}
          onCreate={newEvent}
          onStart={(d) => (start = d)}
          onReschedule={reschedule}
          onPlay={playBlock}
          onCheck={checkItem}
          onCommit={commitDrop}
        />
        </div>
      {/if}
    </main>
    {/if}
    {#if show.chat}
      <ChatPanel
        plan={planChat}
        onProposals={async () => {
          await refresh();
          reviewItems = await api.review();
        }}
        fill={!show.calendar}
        onClose={() => {
          closePanel("chat");
          planChat = false;
        }}
      />
    {/if}
  </div>

  {#if selected && selected.item.kind === "block" && !selected.item.task_uid}
    {@const item = selected.item}
    {@const day = new Date(item.start)}
    {@const onDay = tasksOn(day)}
    <div class="pop-backdrop" role="presentation" onclick={() => (selected = null)}></div>
    <div class="popover" role="dialog" aria-label={t("focus.title", { range: fmtRange(new Date(item.start), new Date(item.end)) })} style="left: {selected.x}px; top: {selected.y}px">
      <div class="pop-title">{t("focus.title", { range: fmtRange(new Date(item.start), new Date(item.end)) })}</div>
      {#if item.status === "missed"}
        <div class="muted">{t("focus.workedOn")}</div>
        {#each focusAll ? openTasks : onDay as task (task.work_uid)}
          <div class="focusrow">
            <span>{task.title}</span>
            <button class="btn small" onclick={() => confirmFocus(item, task, false)}>{t("focus.worked")}</button>
            <button class="btn small primary" onclick={() => confirmFocus(item, task, true)}>{t("focus.workedDone")}</button>
          </div>
        {:else}
          <div class="muted">{t("focus.none")}</div>
        {/each}
        <button class="link small" onclick={() => (focusAll = !focusAll)}>{focusAll ? t("focus.onlyDay") : t("focus.allTasks")}</button>
      {:else}
        <div class="muted">{t("focus.pick")}</div>
        {#each (focusAll ? [...onDay, ...openTasks.filter((x) => !onDay.includes(x) && (!x.repeat || !openTasks.some((y) => y.uid === x.uid && onDay.includes(y))))] : onDay) as task (task.work_uid)}
          {@const inBlock = task.block === item.uid && task.day === dayKey(day)}
          <div class="focusrow" class:picked={inBlock}>
            {#if task.repeat}
              <span class="pickbox" aria-hidden="true">↻</span>
            {:else}
              <input
                type="checkbox"
                checked={inBlock}
                onchange={(e) => pickForBlock(item, task, (e.currentTarget as HTMLInputElement).checked)}
                aria-label={t("focus.pickLabel", { title: task.title })}
              />
            {/if}
            <span>{task.title} <span class="muted">{fmtMinutes(task.duration_min)}{#if task.day && task.day !== dayKey(day)} · {fmtDay(parseDay(task.day))}{/if}</span></span>
            <button
              class="btn small primary"
              title={t("work.startLabel", { title: task.title })}
              aria-label={t("work.startLabel", { title: task.title })}
              onclick={(e) => {
                selected = null;
                startTask({ uid: task.work_uid, title: task.title }, (e.currentTarget as HTMLElement).getBoundingClientRect());
              }}
            >▶</button>
          </div>
        {:else}
          <div class="muted">{t("focus.none")}</div>
        {/each}
        <button class="link small" onclick={() => (focusAll = !focusAll)}>{focusAll ? t("focus.onlyDay") : t("focus.allTasks")}</button>
      {/if}
      <button class="btn close" onclick={() => (selected = null)}>{t("common.close")}</button>
    </div>
  {:else if selected}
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
          <input type="file" accept={jsonAccept()} hidden onchange={importClientFile} />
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

  {#if logging}
    <div class="hint-backdrop" role="presentation" onclick={() => (logging = null)}></div>
    <div class="hint" role="dialog" aria-modal="true" aria-labelledby="log-title">
      <form onsubmit={(e) => { e.preventDefault(); saveLog(); }}>
      <h2 id="log-title">{t("log.title", { title: logging.task.title })}</h2>
      <div class="row"><label>{t("log.from")} <input type="datetime-local" bind:value={logging.from} required /></label></div>
      <div class="row"><label>{t("log.to")} <input type="datetime-local" bind:value={logging.to} required /></label></div>
      <div class="row"><label><input type="checkbox" bind:checked={logging.done} /> {t("log.done")}</label></div>
      <div class="row">
        <span class="spacer"></span>
        <button class="btn" type="button" onclick={() => (logging = null)}>{t("common.cancel")}</button>
        <button class="btn primary" type="submit">{t("log.save")}</button>
      </div>
      </form>
    </div>
  {/if}

  {#if splitting}
    <div class="hint-backdrop" role="presentation" onclick={() => (splitting = null)}></div>
    <div class="hint" role="dialog" aria-modal="true" aria-labelledby="split-title">
      <form onsubmit={(e) => { e.preventDefault(); saveSplit(); }}>
      <h2 id="split-title">{t("split.title", { title: splitting.task.title })}</h2>
      <p>{t("split.hint")}</p>
      {#each splitting.steps as step, i (i)}
        <div class="row">
          <input class="grow" placeholder={t("split.step", { n: i + 1 })} aria-label={t("split.step", { n: i + 1 })} bind:value={step.title} />
          <input type="number" min="5" step="5" style="width: 5em" aria-label={t("split.minutes")} bind:value={step.min} /> min
        </div>
      {/each}
      <div class="row">
        <button class="link" type="button" onclick={() => splitting && (splitting.steps = [...splitting.steps, { title: "", min: 30 }])}>{t("split.add")}</button>
        <span class="spacer"></span>
        <button class="btn" type="button" onclick={() => (splitting = null)}>{t("common.cancel")}</button>
        <button class="btn primary" type="submit" disabled={splitting.steps.filter((x) => x.title.trim()).length < 2}>{t("split.save")}</button>
      </div>
      </form>
    </div>
  {/if}

  {#if stateEdit}
    <div class="hint-backdrop" role="presentation" onclick={() => (stateEdit = null)}></div>
    <div class="hint" role="dialog" aria-modal="true" aria-labelledby="state-title">
      <form onsubmit={(e) => { e.preventDefault(); saveState(); }}>
      <h2 id="state-title">{t("state.title")}</h2>
      <div class="row"><input class="grow" placeholder={t("state.namePlaceholder")} aria-label={t("state.name")} bind:value={stateEdit.item.title} required /></div>
      <div class="row"><label>{t("state.from")} <input type="datetime-local" bind:value={stateEdit.from} required /></label></div>
      <div class="row"><label>{t("state.until")} <input type="datetime-local" bind:value={stateEdit.until} required={!!stateEdit.repeat} /></label></div>
      <div class="row"><label>{t("event.repeat")}
        <select bind:value={stateEdit.repeat}>
          <option value="">{t("rrule.none")}</option>
          {#each stateRepeats as o (o.rrule)}<option value={o.rrule}>{o.label}</option>{/each}
        </select></label></div>
      <div class="row"><label><input type="checkbox" bind:checked={stateEdit.noFocus} /> {t("state.noFocus")}</label></div>
      <div class="row"><label>{t("state.focusMax")} <input type="number" min="0" step="15" style="width: 5em" bind:value={stateEdit.focusMax} /></label></div>
      {#if recurringTasks.length}
        <p>{t("state.pause")}</p>
        {#each recurringTasks as r (r.uid)}
          <div class="row"><label><input type="checkbox" value={r.uid} bind:group={stateEdit.paused} /> {r.title}</label></div>
        {/each}
      {/if}
      <div class="row"><textarea class="grow" rows="2" placeholder={t("state.notes")} aria-label={t("state.notes")} bind:value={stateEdit.item.notes}></textarea></div>
      <div class="row">
        {#if stateEdit.item.uid}<button class="btn danger" type="button" onclick={() => stateEdit && deleteState(stateEdit.item)}>{t("common.delete")}</button>{/if}
        <span class="spacer"></span>
        <button class="btn" type="button" onclick={() => (stateEdit = null)}>{t("common.cancel")}</button>
        <button class="btn primary" type="submit">{t("common.save")}</button>
      </div>
      </form>
    </div>
  {/if}

  {#if groupDialog}
    <div class="hint-backdrop" role="presentation" onclick={() => (groupDialog = null)}></div>
    <div class="hint" role="dialog" aria-modal="true" aria-labelledby="group-title">
      {#if groupDialog.kind === "invite"}
        <h2 id="group-title">{t("group.inviteTitle", { account: accountName(groupDialog.account) })}</h2>
        <p>{t("group.inviteHow")}</p>
        <Qr text={groupDialog.code} />
        <output class="code" aria-label={t("group.code")}>{groupDialog.code}</output>
        <p><strong>{t("group.check", { check: groupDialog.check })}</strong></p>
        <div class="row">
          <button class="btn" onclick={() => navigator.clipboard.writeText(groupDialog?.code ?? "").catch(() => {})}>{t("common.copy")}</button>
          <span class="spacer"></span>
          <button class="btn primary" onclick={() => (groupDialog = null)}>{t("common.done")}</button>
        </div>
      {:else}
        <h2 id="group-title">{t("group.joinTitle", { account: accountName(groupDialog.account) })}</h2>
        <p>{t("group.joinHow")}</p>
        {#if groupDialog.check}
          <p><strong>{t("group.check", { check: groupDialog.check })}</strong></p>
          <div class="row"><span class="spacer"></span><button class="btn primary" onclick={() => (groupDialog = null)}>{t("common.done")}</button></div>
        {:else}
          <form class="row" onsubmit={(e) => { e.preventDefault(); joinGroup(); }}>
            <input class="grow" aria-label={t("group.code")} placeholder={t("group.code")} bind:value={groupDialog.code} required />
            <button class="btn primary" type="submit">{t("side.join")}</button>
          </form>
        {/if}
      {/if}
    </div>
  {/if}

  {#if searching}
    <div class="pop-backdrop" role="presentation" onclick={() => (searching = null)}></div>
    <div class="search" role="dialog" aria-label={t("search.title")}>
      <!-- svelte-ignore a11y_autofocus -->
      <input
        type="search"
        autofocus
        placeholder={t("search.placeholder")}
        aria-label={t("search.title")}
        bind:value={searching.query}
        oninput={onSearchInput}
        onkeydown={(e) => {
          if (e.key === "Enter" && searching?.hits[0]) jumpTo(searching.hits[0]);
        }}
      />
      <ul role="listbox" aria-label={t("search.results")}>
        {#each searching.hits as h (h.kind + h.uid)}
          <li>
            <button class="hit" onclick={() => jumpTo(h)}>
              <i class="dot" style={accountStyle(h.account)} aria-hidden="true"></i>
              <span class="tt">{#if h.recurring}↻ {/if}{h.title || t("common.untitledPlain")}</span>
              <span class="meta">{hitWhen(h)} · {accountLabel(h.account)}{#if h.location} · {h.location}{/if}{#if new Date(h.end) < new Date(clock)} · {t("search.past")}{/if}</span>
            </button>
          </li>
        {:else}
          {#if searching.query.trim() && !searching.busy}<li class="muted">{t("search.none")}</li>{/if}
        {/each}
      </ul>
    </div>
  {/if}

  {#if asking}
    <div class="hint-backdrop" role="presentation" onclick={() => answer(false)}></div>
    <div class="hint" role="alertdialog" aria-modal="true" aria-labelledby="ask-title" aria-describedby="ask-text">
      <h2 id="ask-title">{asking.title}</h2>
      <p id="ask-text">{asking.text}</p>
      <div class="row">
        <span class="spacer"></span>
        <button class="btn" onclick={() => answer(false)}>{t("common.cancel")}</button>
        <!-- svelte-ignore a11y_autofocus -->
        <button class="btn primary" class:danger={asking.danger} autofocus onclick={() => answer(true)}>{asking.ok}</button>
      </div>
    </div>
  {/if}

  {#if rotating && !keyDialog}
    <div class="hint-backdrop" role="presentation"></div>
    <div class="hint" role="dialog" aria-modal="true" aria-busy="true"><p role="status">{t("key.rotating")}</p></div>
  {/if}

  {#if keyDialog}
    <div class="hint-backdrop" role="presentation" onclick={() => keyDialog?.kind === "rekey" && (keyDialog = null)}></div>
    <div class="hint" role="dialog" aria-modal="true" aria-labelledby="key-title">
      {#if keyDialog.kind === "code"}
        <h2 id="key-title">{t("common.recoveryCode")}</h2>
        <p>{t("key.newCode")}</p>
        {#if rotating}<p class="muted" role="status">{t("key.rotating")}</p>{/if}
        <Qr text={keyDialog.value} />
        <output class="code" aria-label={t("common.recoveryCode")}>{keyDialog.value}</output>
        <div class="row">
          <button class="btn" onclick={() => navigator.clipboard.writeText(keyDialog?.value ?? "").catch(() => {})}>{t("common.copy")}</button>
          <span class="spacer"></span>
          <button class="btn primary" onclick={() => (keyDialog = null)}>{t("common.done")}</button>
        </div>
      {:else}
        <h2 id="key-title">{t("key.rekeyTitle")}</h2>
        <form class="row" onsubmit={(e) => { e.preventDefault(); rekey(); }}>
          <input class="grow" aria-label={t("common.recoveryCode")} bind:value={keyDialog.value} required />
          <button class="btn" type="button" onclick={() => (keyDialog = null)}>{t("common.cancel")}</button>
          <button class="btn primary" type="submit">{t("common.save")}</button>
        </form>
      {/if}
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
      {categories}
    />
  {/if}

  {#if showReview}
    <ReviewDrawer
      mobile={android}
      items={android ? invitations : reviewItems}
      {refresh}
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
    font-weight: 600;
    letter-spacing: -0.3px;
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
  .cat {
    margin: 10px 0 2px;
    font-size: 12px;
    font-weight: 600;
    color: var(--text-soft);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .hint-line {
    margin: 0 0 4px;
  }
  .tasks li[draggable="true"] {
    cursor: grab;
  }
  .tasks li.other {
    opacity: 0.6;
  }
  .daychip {
    flex: none;
    border: 1px dashed var(--line);
    background: none;
    border-radius: 12px;
    padding: 2px 6px;
    font-size: 11px;
    color: var(--text-soft);
    white-space: nowrap;
  }
  .daychip.set {
    border-style: solid;
    color: var(--text);
    background: var(--accent-soft);
  }
  .daymenu,
  .followup {
    order: 4;
    flex-basis: 100%;
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    padding: 2px 4px 4px 24px;
  }
  .meta .warn {
    color: var(--danger);
  }
  .alarms {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 6px 12px;
    background: var(--danger-soft);
    border-bottom: 1px solid var(--line);
  }
  .alarm {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    font-size: 13px;
  }
  .alarm .picks {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
  }
  .focusrow {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .focusrow.picked > span {
    font-weight: 600;
  }
  .pickbox {
    width: 16px;
    text-align: center;
    color: var(--text-soft);
  }
  .focusrow > span {
    flex: 1;
    min-width: 0;
  }
  .hint .grow {
    flex: 1;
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
    color: var(--on-accent);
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
  .acc > .contacts {
    grid-column: 2 / 4;
    grid-row: 4;
    display: flex;
    align-items: center;
    gap: 6px;
    margin-left: 18px;
    font-size: 12px;
    color: var(--text-soft);
  }
  .acc > .grp {
    grid-column: 2 / 4;
    grid-row: 3;
    display: flex;
    flex-wrap: wrap;
    gap: 2px 10px;
    margin-left: 18px;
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
  .sw.block-focus {
    background: repeating-linear-gradient(
      135deg,
      color-mix(in srgb, var(--task) 14%, var(--bg)),
      color-mix(in srgb, var(--task) 14%, var(--bg)) 4px,
      color-mix(in srgb, var(--task) 22%, var(--bg)) 4px,
      color-mix(in srgb, var(--task) 22%, var(--bg)) 8px
    );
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
    display: flex;
    flex-direction: column;
  }
  .calview {
    flex: 1;
    min-height: 0;
  }
  .connect-banner {
    flex: none;
    display: flex;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
    padding: 8px 16px;
    background: var(--warn-soft);
    color: var(--warn);
    border-bottom: 1px solid var(--line);
    font-size: 13px;
  }
  .connect-banner span {
    flex: 1;
    min-width: 200px;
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
    background: var(--scrim);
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
    border-radius: 28px;
    box-shadow: var(--shadow);
    padding: 24px 28px;
  }
  .hint h2 {
    margin: 0 0 8px;
    font-size: 22px;
    font-weight: 600;
    letter-spacing: -0.3px;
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
    background: var(--text);
    color: var(--bg);
    font-weight: 500;
    border-radius: 16px;
    padding: 12px 16px;
    max-width: 480px;
    box-shadow: var(--shadow);
  }
  .toast.error {
    background: var(--danger);
    color: var(--on-accent);
  }
  .toast.ok {
    background: var(--ok);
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

  /* The panels: task list, calendar, assistant side by side. */
  .panels {
    display: flex;
    gap: 2px;
  }
  .panels .btn {
    padding-inline: 10px;
  }
  .panel {
    display: flex;
    flex-direction: column;
    min-height: 0;
    min-width: 0;
    overflow-y: auto;
    border-left: 1px solid var(--line);
  }
  .tasklist {
    width: 340px;
    flex: none;
    padding: 12px 12px 24px;
  }
  .tasklist.fill {
    width: auto;
    flex: 1;
    padding: 16px 24px 32px;
  }
  /* Without the calendar the list gets the room: categories in columns. */
  .tasklist.fill .cats {
    columns: 340px;
    column-gap: 28px;
  }
  .devring {
    display: inline-flex;
    gap: 6px;
    align-items: center;
    cursor: pointer;
  }
  .ctx-hint {
    margin: 0 0 4px;
    font-size: 12px;
  }
  .ctxlist {
    list-style: none;
    margin: 0 0 4px;
    padding: 0;
  }
  .ctxlist li {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 13px;
  }
  .ctxpick {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin: 4px 0;
  }
  .ctxpick select {
    max-width: 100%;
  }
  .ctxname {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .catgroup {
    break-inside: avoid;
    border-radius: 6px;
  }
  .catgroup.drop {
    outline: 2px dashed var(--accent);
    outline-offset: 2px;
  }
  /* By day: today, tomorrow and later one below the other, split by a rule. */
  .tasklist.fill .cats.days {
    columns: auto;
  }
  .dayrule {
    border: 0;
    border-top: 1px solid var(--line);
    margin: 12px 0 4px;
  }
  .empty-day {
    margin: 2px 0 4px;
    font-size: 12px;
  }
  .listmode {
    display: flex;
    gap: 4px;
    margin: 2px 0 6px;
  }
  .panel-head {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 4px;
  }
  .panel-head h3 {
    flex: 1;
    margin: 0;
  }
  .search {
    position: fixed;
    z-index: 30;
    top: 60px;
    right: 16px;
    width: min(460px, calc(100vw - 24px));
    max-height: min(70vh, 560px);
    display: flex;
    flex-direction: column;
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: 14px;
    box-shadow: var(--shadow);
    overflow: hidden;
  }
  .search input {
    margin: 10px;
  }
  .search ul {
    list-style: none;
    margin: 0;
    padding: 0 6px 8px;
    overflow-y: auto;
  }
  .search li.muted {
    padding: 8px 10px;
  }
  .search .hit {
    width: 100%;
    display: grid;
    grid-template-columns: auto 1fr;
    column-gap: 8px;
    align-items: center;
    text-align: left;
    border: 0;
    background: none;
    padding: 6px 8px;
    border-radius: 10px;
    color: var(--text);
  }
  .search .hit:hover,
  .search .hit:focus-visible {
    background: var(--bg-hover);
  }
  .search .hit .dot {
    grid-row: 1 / 3;
  }
  .search .tt {
    font-size: 13.5px;
    font-weight: 500;
  }
  .search .meta {
    font-size: 12px;
    color: var(--text-soft);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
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
      background: var(--scrim);
    }
    .cal {
      border-left: 0;
    }
    .panel {
      border-left: 0;
    }
    .tasklist,
    .tasklist.fill {
      width: auto;
      flex: 1;
      padding: 12px 14px 24px;
    }
    .panels .label {
      display: none;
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
