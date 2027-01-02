<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { VIEWS, initialView, rememberView, type CalendarView } from "./lib/views";
  import { jsonAccept } from "./lib/files";
  import { LOCALES, i18n, t, tn } from "./lib/i18n/index.svelte";
  import ChatPanel from "./lib/ChatPanel.svelte";
  import ClaudeConsent from "./lib/ClaudeConsent.svelte";
  import McpConsent from "./lib/McpConsent.svelte";
  import MeetingBanner from "./lib/MeetingBanner.svelte";
  import MeetingEditor from "./lib/MeetingEditor.svelte";
  import { asEvent, fromEvent, meetingOf, toCancel } from "./lib/meetings";
  import McpSettings from "./lib/McpSettings.svelte";
  import EventEditor from "./lib/EventEditor.svelte";
  import ReviewDrawer from "./lib/ReviewDrawer.svelte";
  import Setup from "./lib/Setup.svelte";
  import AddCalendar from "./lib/AddCalendar.svelte";
  import SettingRow from "./lib/SettingRow.svelte";
  import Settings, { type SettingsTab } from "./lib/Settings.svelte";
  import Tour, { tourSeen } from "./lib/Tour.svelte";
  import EventCard from "./lib/EventCard.svelte";
  import FocusHours from "./lib/FocusHours.svelte";
  import PlannerSettings from "./lib/PlannerSettings.svelte";
  import ArchivePreview from "./lib/mail/ArchivePreview.svelte";
  import { mailInvitations, reviewButton } from "./lib/mail/found";
  import MailView from "./lib/MailView.svelte";
  import { mailLayers } from "./lib/mail/layers.svelte";
  import MomentField from "./lib/MomentField.svelte";
  import PlanDay from "./lib/PlanDay.svelte";
  import QuickAdd, { type QuickType } from "./lib/QuickAdd.svelte";
  import StateEditor from "./lib/StateEditor.svelte";
  import WeekReview from "./lib/WeekReview.svelte";
  import Dialog from "./lib/Dialog.svelte";
  // The one logo (brand/logo.svg); native icons and the website derive from it (brand/sync.sh).
  import logoUrl from "../../../brand/logo.svg";
  import TaskEditor from "./lib/TaskEditor.svelte";
  import Icon from "./lib/Icon.svelte";
  import MiniMonth from "./lib/MiniMonth.svelte";
  import TaskList from "./lib/TaskList.svelte";
  import { loadPanel, savePanel, type PanelState } from "./lib/panel";
  import Qr from "./lib/Qr.svelte";
  import { THEMES, theme } from "./lib/theme.svelte";
  import ReleaseBanner from "./lib/ReleaseBanner.svelte";
  import UpdateBanner from "./lib/UpdateBanner.svelte";
  import UpdateSettings from "./lib/UpdateSettings.svelte";
  import { REPOSITORY, versionLabel, versionUrl } from "./lib/version";
  import { cancelPermission, openHint, resumeUpdate, updates, watchUpdates } from "./lib/updates.svelte";
  import { changes, onChange, synced } from "./lib/changes.svelte";
  import Cheer, { cheer, cheerLine } from "./lib/Cheer.svelte";
  import { accountLabel, accountStyle, accounts, STATES } from "./lib/accounts.svelte";
  import type { AppVersion, Planner } from "./lib/api";
  import { gigabytes } from "./lib/size";
  import { api, dayKey, emptyEvent, emptyTask, parseDay, taskOf, type Alarms, type AccountName, type AgentBackend, type CalendarChoice, type Provider, type CalItem, type EventDto, type ReviewItem, type Shared, type ContextCalendar, type DeviceModelStatus, type FocusHours as Hours, type Meeting, type MeetingWeek, type StateDto, type Status, type SyncResult, type TaskDto, type Unconfirmed } from "./lib/api";
  import { addDays, fmtDayMonth, fmtMinutes, fmtMonthRange, isoWeek, fmtRange, fmtTime, fromLocalInput, sameDay, startOfDay, startOfWeek, toLocalInput } from "./lib/dates";
  import EndlessBreak from "./lib/EndlessBreak.svelte";
  import { breakUntil, freeEnd } from "./lib/free";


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
  /** The editor opens to delete: it asks which events of the series. */
  let deletingEvent = $state(false);
  type Point = { x: number; y: number };
  /** An event shown at a glance, next to where it was clicked. */
  let viewing = $state<{ event: EventDto; at: Point } | null>(null);
  /** The short form for a new entry. */
  let quick = $state<{ type: QuickType; start: Date; end: Date | null; allDay: boolean; at: Point } | null>(null);
  let draft = $state<{ start: Date; end: Date; title: string } | null>(null);
  let creating = $state(false);
  let planning = $state(false);
  let weekReview = $state(false);
  let settings = $state<SettingsTab | null>(null);
  let accountMenu = $state(false);
  let adding = $state(false);
  /** Joining a group starts with the calendar shared with it. */
  let joining = $state(false);
  let touring = $state(false);
  let highlight = $state<string | null>(null);
  let selected = $state<{ item: CalItem; x: number; y: number } | null>(null);
  let syncing = $state(false);
  /** The background sync is running (the folder answers "busy" meanwhile). */
  let bgSyncing = $state(false);
  let lastSync = $state<Date | null>(null);
  let toasts = $state<{ id: number; text: string; kind: "ok" | "error" | "info"; undo: number | null }[]>([]);
  let hidden = $state<Record<string, boolean>>({});
  let hasEditor = $state(false);
  // Beside the calendar: the task list or the assistant. On phones and in narrow
  // windows one of the three at a time, chosen in the bar at the bottom.
  let panel = $state<PanelState>(loadPanel());
  let solo = $state<"calendar" | "mail" | PanelState["tab"]>("calendar");
  /** Wide windows: the mail instead of the calendar and its panel. */
  let mail = $state(false);
  let narrow = $state(window.matchMedia("(max-width: 760px)").matches);
  /** No room for the side bar: the month in the header opens it. */
  let tight = $state(window.matchMedia("(max-width: 1000px)").matches);
  $effect(() => savePanel($state.snapshot(panel)));
  const show = $derived.by(() => {
    const tab = hasAssistant ? panel.tab : "tasks";
    if (hasMail && (narrow ? solo === "mail" : mail)) return { tasks: false, calendar: false, chat: false, mail: true };
    if (narrow) {
      const only = (solo === "chat" && !hasAssistant) || solo === "mail" ? "calendar" : solo;
      return { tasks: only === "tasks", calendar: only === "calendar", chat: only === "chat", mail: false };
    }
    return { tasks: panel.open && tab === "tasks", calendar: !(panel.open && panel.wide), chat: panel.open && tab === "chat", mail: false };
  });
  /** Loaded with its first use, then kept: a chat goes on behind the task list. */
  let chatUsed = $state(false);
  $effect(() => {
    if (show.chat) chatUsed = true;
  });
  function openPanel(tab: PanelState["tab"]) {
    panel = { ...panel, open: true, tab };
    solo = tab;
    mail = false;
  }
  function openMail() {
    solo = "mail";
    mail = true;
    showSide = false;
  }
  function closePanel() {
    panel = { ...panel, open: false };
    solo = "calendar";
  }
  function toggleChat() {
    if (!hasAssistant) return;
    if (show.chat) closePanel();
    else openPanel("chat");
  }
  function showCalendar() {
    solo = "calendar";
    mail = false;
    panel = { ...panel, wide: false };
  }

  // Event search (title, place, notes), from the header.
  type Hit = Awaited<ReturnType<typeof api.searchEvents>>[number];
  let searching = $state<{ query: string; hits: Hit[]; busy: boolean } | null>(null);
  /** Shown before anything is typed. */
  let upcoming = $state<Hit[]>([]);
  async function openSearch() {
    searching ??= { query: "", hits: [], busy: false };
    try {
      const now = new Date();
      const next = await api.calendar(now, addDays(now, 14));
      upcoming = next.filter((i) => i.kind === "event" && Date.parse(i.end) > now.getTime()).sort((a, b) => Date.parse(a.start) - Date.parse(b.start)).slice(0, 6) as Hit[];
    } catch {
      upcoming = [];
    }
  }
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
    if (!show.calendar) showCalendar();
    start = view.startFor(new Date(hit.start));
    highlight = hit.uid;
    setTimeout(() => (highlight = null), 4000);
  }
  function hitWhen(h: Hit): string {
    const s = new Date(h.start);
    return h.all_day ? fmtDayMonth(s) : `${fmtDayMonth(s)} ${fmtTime(s)}`;
  }
  const android = /Android/i.test(navigator.userAgent);
  /** Mailboxes exist on the desktop and on Android. */
  const hasMail = $derived(hasEditor || android);
  /** The assistant: on the desktop, and on phones that can run its model. */
  let hasAssistant = $state(false);
  let deviceModel = $state<DeviceModelStatus | null>(null);
  /** Who answers in the assistant on this device. */
  let agentBackend = $state<AgentBackend>("ollama");
  /** The model of the assistant last chosen; the chat shows it before it has asked. */
  let agentModel = $state("");
  /** The Claude model waiting for the answer whether what the assistant sees may go to Anthropic. */
  let askingClaude = $state<string | null>(null);
  /** Other AI programs: the question before, and a counter that makes the settings look again. */
  let askingMcp = $state(false);
  let mcpVersion = $state(0);
  async function allowMcp(allow: boolean) {
    askingMcp = false;
    try {
      // Allowing comes from the dialog only, which is the consent.
      await api.mcpAllow(allow, allow);
    } catch (e) {
      toast(String(e), "error");
    }
    mcpVersion++;
  }

  $effect(() => {
    if (hasAssistant && status?.open) void api.agentBackend().then((b) => (agentBackend = b), () => {});
  });

  // The settings show whether the phone has its model; the chat downloads it.
  $effect(() => {
    if (settings === "assistant" && !hasEditor) void api.deviceModel().then((m) => (deviceModel = m), () => {});
  });
  async function deleteModel() {
    try {
      await api.deviceModelRemove();
      deviceModel = await api.deviceModel();
    } catch (e) {
      toast(String(e), "error");
    }
  }

  /** The one way to choose who answers: from the list in the chat. */
  async function chooseModel(backend: AgentBackend, model: string, consent = false) {
    if (backend === "claude" && agentBackend !== "claude" && !consent) {
      askingClaude = model;
      return;
    }
    askingClaude = null;
    try {
      await api.agentChoose(backend, model, consent);
      agentModel = model;
      agentBackend = backend;
    } catch (e) {
      toast(String(e), "error");
    }
  }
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
    showCalendar();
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
  let states = $state<StateDto[]>([]);
  const activeStates = $derived(states.filter((s) => s.active).map((s) => s.title));
  let alarms = $state<Alarms>({ reminders: [], free_window: null, free_day: null, overrun: null });
  let logging = $state<{ task: TaskDto; from: string; to: string; done: boolean } | null>(null);
  let splitting = $state<{ task: TaskDto; steps: { title: string; min: number }[] } | null>(null);
  let stateEdit = $state<StateDto | null>(null);
  let groupDialog = $state<{ kind: "invite" | "join"; account: AccountName; code: string; check: string } | null>(null);
  let keyDialog = $state<{ kind: "code" | "rekey"; value: string } | null>(null);
  /** Re-encrypting after a new personal key: the dialog shows it is busy. */
  let rotating = $state(false);
  /** Our own "are you sure?": window.confirm() does not show in the app's web view. */
  let asking = $state<{ title: string; text: string; ok: string; danger: boolean; careful: boolean; notice?: boolean; resolve: (yes: boolean) => void } | null>(null);
  /** `careful`: "Cancel" has the focus, so that a key held too long does not say yes. */
  function ask(title: string, text: string, ok: string, danger = false, careful = false): Promise<boolean> {
    asking?.resolve(false);
    return new Promise((resolve) => (asking = { title, text, ok, danger, careful, resolve }));
  }
  /** Something the user has to act on: stays until it is closed, unlike a toast. */
  function tell(title: string, text: string) {
    asking?.resolve(false);
    asking = { title, text, ok: t("common.close"), danger: false, careful: false, notice: true, resolve: () => {} };
  }
  /** `autofocus` does nothing while something else has the focus, e.g. the link that was opened. */
  function focusIfCareful(button: HTMLButtonElement) {
    // Once, when the question appears.
    if (untrack(() => asking?.careful)) button.focus();
  }
  function answer(yes: boolean) {
    asking?.resolve(yes);
    asking = null;
  }
  /** A link in the chat may carry calendar text to a stranger who got the model to write
   *  it (rule 5), so the whole address is shown before anything is opened. */
  async function openChatLink(url: string) {
    if (!(await ask(t("chat.linkTitle"), `${t("chat.linkText")}\n\n${url}`, t("chat.linkOpen"), false, true))) return;
    api.openUrl(url).catch((e) => toast(String(e), "error"));
  }
  /** The installed version, for the bottom of the sidebar. */
  let version = $state<AppVersion | null>(null);
  api.appVersion().then((v) => (version = v), () => {});
  /** A page of the project, in the system browser. */
  const openPage = (url: string) => void api.openUrl(url).catch((e) => toast(String(e), "error"));
  /** Counts the "Plan my day" requests to the assistant. */
  let planChat = $state(0);
  const recurringTasks = $derived(tasks.filter((t) => t.repeat));
  const fmtDay = (d: Date) => (sameDay(d, new Date(clock)) ? t("alarm.today") : fmtDayMonth(d));
  const pending = $derived(status?.pending ?? 0);
  const invitations = $derived(mailInvitations(reviewItems));
  const fromMail = $derived(pending > 0 ? invitations.length : 0);
  const mailLabel = $derived(fromMail ? `${t("mail.nav")}, ${tn("mail.waiting", fromMail)}` : t("mail.nav"));
  /** Ticks while the app is open, for the running time in the task list. */
  let clock = $state(Date.now());

  let toastId = 0;
  const undoLabel = $derived(t("common.undo"));
  /** `undo`: the number of the action (see `Done`), offered as a button. It goes a
   *  little before the action can no longer be undone. */
  function toast(text: string, kind: "ok" | "error" | "info" = "info", undo: number | null = null) {
    const id = ++toastId;
    toasts = [...toasts, { id, text, kind, undo }];
    setTimeout(() => dismiss(id), kind === "error" || undo !== null ? 9000 : 4500);
  }
  async function undoAction(id: number) {
    selected = null;
    try {
      await api.undo(id);
      toast(t("toast.undone"), "ok");
    } catch (e) {
      toast(String(e), "error");
    } finally {
      await refresh();
    }
  }
  /** Nothing can be undone any longer: the buttons go. */
  function endUndo() {
    toasts = toasts.filter((x) => x.undo === null);
  }
  function dismiss(id: number) {
    toasts = toasts.filter((t) => t.id !== id);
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

  let unconfirmed = $state<Unconfirmed[]>([]);
  let meetings = $state<Meeting[]>([]);
  /** The rule being edited. */
  let meetingEdit = $state<Meeting | null>(null);
  const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;

  /** From the event editor: the rule the event belongs to, or a new one from what was typed. */
  function openMeeting(draft: EventDto) {
    closeEditor();
    meetingEdit = meetingOf(meetings, draft.uid) ?? fromEvent(draft, zone);
  }
  function newMeeting() {
    settings = null;
    const start = addDays(startOfDay(new Date()), 1);
    start.setHours(10);
    const account = status?.accounts.find((a) => a.private)?.account ?? "private";
    meetingEdit = fromEvent(
      { uid: "", title: "", location: "", notes: "", account, start: start.toISOString(), end: new Date(start.getTime() + 30 * 60_000).toISOString(), repeat: "", busy: true, encrypt: true, fixed: false, all_day: false },
      zone,
    );
  }
  async function endMeeting(m: Meeting) {
    const n = toCancel(m, new Date());
    const text = n ? tn("meeting.endText", n, { title: m.title }) : t("meeting.endNone", { title: m.title });
    if (!(await ask(t("meeting.endTitle"), text, t("meeting.end"), true))) return;
    try {
      await api.endMeeting(m.uid);
      meetingEdit = null;
      toast(t("meeting.ended"), "ok");
    } catch (e) {
      toast(String(e), "error");
    }
    await refresh();
  }
  async function answerMeeting(event: string, reply: "told" | "stay" | "skip") {
    try {
      await api.answerMeeting(event, reply);
    } catch (e) {
      toast(String(e), "error");
    }
    await refresh();
  }
  async function moveMeeting(event: string) {
    try {
      editEvent(await api.getEvent(event, null));
    } catch (e) {
      toast(String(e), "error");
    }
  }
  /** The week counts as answered once the user has saved a time of their own. */
  let choosing: string | null = null;
  function chooseMeetingTime(m: Meeting, week: MeetingWeek) {
    editEvent(asEvent(m, week, new Date()));
    choosing = week.event;
  }
  async function setFreeBusy(account: AccountName, on: boolean) {
    try {
      if (on) {
        loggingIn = account;
        if (!(await api.enableFreeBusy(account))) toast(t("meeting.freeBusyDenied"), "error");
      } else {
        await api.disableFreeBusy(account);
      }
    } catch (e) {
      toast(String(e), "error");
    } finally {
      loggingIn = null;
    }
    await refresh();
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
      const [nextItems, nextTasks, nextStates, nextAlarms, nextUnconfirmed, nextMeetings] = await Promise.all([api.calendar(from, to), api.tasks(), api.states(), api.alarms(), api.unconfirmedDetails(), api.meetings()]);
      if (seq === loadSeq) setItems(nextItems);
      setTasks(nextTasks);
      if (JSON.stringify(nextStates) !== JSON.stringify(states)) states = nextStates;
      setAlarms(nextAlarms);
      if (JSON.stringify(nextUnconfirmed) !== JSON.stringify(unconfirmed)) unconfirmed = nextUnconfirmed;
      if (JSON.stringify(nextMeetings) !== JSON.stringify(meetings)) meetings = nextMeetings;
      // The open settings follow what a sync brings.
      if (settings && planner) planner = await api.planner();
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
      // What can still be undone is not sent yet.
      if (syncing || changes.waiting > 0 || toasts.some((x) => x.undo !== null)) syncSoon();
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
    // The review comes first, but what the user hid leaves the calendars all the same.
    const reviewFirst = !android && pending > 0;
    if (reviewFirst && !auto) {
      reviewItems = await api.review();
      showReview = true;
      toast(t("toast.reviewFirst"), "info");
    }
    syncing = true;
    try {
      if (!auto) {
        // "Send now": what was offered to be undone goes along.
        await api.undoEnd();
        endUndo();
      }
      const r = await api.sync();
      if (r.offline) {
        // Without a connection an automatic attempt stays quiet.
        if (!auto) toast(t("toast.offline"), "info");
        return;
      }
      if (r.review_first) {
        if (!auto && !reviewFirst) toast(t("toast.reviewFirst"), "info");
        return;
      }
      if (!r.held) synced(taken);
      report(r, auto);
    } catch (e) {
      toast(t("toast.syncFailed", { error: String(e) }), "error");
    } finally {
      syncing = false;
      await refresh();
      // Changes made while it ran go out with the next one. Older ones wait for the review.
      if (changes.changed > (reviewFirst ? taken : 0)) syncSoon();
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
    } else if (s.error && s.error !== lastAutoError && status?.ready !== false) {
      lastAutoError = s.error;
      toast(t("toast.syncFailed", { error: s.error }), "error");
    }
    void refresh();
  }

  // The mailboxes are checked after a sync, on their own: a slow mail server delays only this.
  function onMailChecked(warnings: string[]) {
    for (const w of warnings) toast(w, "error");
    void refresh();
  }

  function goToday() {
    start = view.startFor(new Date());
  }

  /** A day picked in the month. */
  function goTo(day: Date) {
    start = view.startFor(day);
    showSide = false;
    if (!show.calendar) showCalendar();
  }

  /** Switching keeps today in view if it is visible, otherwise the first visible day. */
  function setView(v: CalendarView) {
    const today = startOfDay(new Date());
    const showsToday = today >= start && today <= lastShown;
    view = v;
    rememberView(v);
    start = v.startFor(showsToday ? today : start);
    // On the phone the switch is in the side menu.
    showSide = false;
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
          viewing = { event: ev, at: beside(rect) };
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
  let archiveToken = $state("");
  let shared = $state<Shared | null>(null);
  $effect(() => {
    if (!shared || !status?.open) return;
    const s = shared;
    shared = null;
    if (s.kind === "mail") {
      if (/^[0-9a-v]{32}$/.test(s.title)) archiveToken = s.title;
      else openMail();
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

  /** Where the pointer went down last: the short form opens next to it. */
  let pointer: Point = { x: 280, y: 90 };
  const nextHalfHour = () => new Date(Math.ceil(Date.now() / 1_800_000) * 1_800_000);

  function add(type: QuickType, at: Point = { x: 276, y: 84 }) {
    creating = false;
    // On a day being looked at rather than today, at a plain hour.
    const now = nextHalfHour();
    const shown = new Date() >= start && new Date() < addDays(lastShown, 1);
    const from = shown ? now : new Date(start.getFullYear(), start.getMonth(), start.getDate(), 10);
    quick = { type, start: from, end: null, allDay: type === "state", at };
  }
  /** Free time clicked or marked in the calendar. */
  function newEvent(at: Date, allDay = false, end?: Date) {
    quick = { type: "event", start: at, end: end ?? null, allDay, at: { x: pointer.x + 24, y: pointer.y - 60 } };
  }

  async function saveFocus(account: string, from: Date, to: Date) {
    const { undo } = await api.addFocus(account, from, to);
    toast(t("toast.focusCreated"), "ok", undo);
    await refresh();
  }
  async function removeFocus(uid: string) {
    selected = null;
    try {
      const { undo } = await api.removeFocus(uid);
      toast(t("toast.focusRemoved"), "ok", undo);
    } catch (e) {
      toast(String(e), "error");
    } finally {
      await refresh();
    }
  }

  /** Drag and drop in a view. */
  async function reschedule(item: CalItem, s: Date, e: Date) {
    try {
      const { undo } = await api.reschedule(item.uid, s, e, item.recurring ? item.start : null);
      toast(t(item.kind === "block" ? "toast.blockMoved" : "toast.eventMoved"), "ok", undo);
    } catch (err) {
      toast(String(err), "error");
    } finally {
      await refresh();
    }
  }

  async function endBreak(item: CalItem, end: Date) {
    try {
      const { undo } = await api.reschedule(item.uid, new Date(item.start), end);
      toast(t("toast.eventSaved"), "ok", undo);
    } catch (err) {
      toast(String(err), "error");
    } finally {
      await refresh();
    }
  }

  async function saveEvent(e: EventDto, allowPlaintext: boolean, onlyThis = false) {
    const { undo } = await api.saveEvent(e, allowPlaintext, onlyThis);
    toast(t(e.host_other ? "toast.suggested" : e.uid ? "toast.eventSaved" : "toast.eventCreated"), "ok", undo);
    if (choosing && !e.uid) await api.answerMeeting(choosing, "told");
    await refresh();
  }

  /** Next to an entry: to its right, or to its left where that is too narrow. */
  function beside(rect: DOMRect): Point {
    const x = rect.right + 8;
    return { x: x + 400 > window.innerWidth ? Math.max(12, rect.left - 408) : x, y: rect.top - 20 };
  }

  function editEvent(event: EventDto, toDelete = false) {
    viewing = null;
    deletingEvent = toDelete;
    editingEvent = event;
  }

  /** Also the question about deleting ends, or the next event would open with it. */
  function closeEditor() {
    editingEvent = null;
    deletingEvent = false;
    choosing = null;
  }

  /** Delete from the card. For a series the editor asks which events. */
  async function deleteViewed(ev: EventDto) {
    if (ev.occurrence && ev.repeat) return editEvent(ev, true);
    if (!(await ask(t("card.deleteTitle"), t("card.deleteText", { title: ev.title || t("common.untitledPlain") }), t("common.delete"), true))) return;
    viewing = null;
    try {
      await deleteEvent(ev);
    } catch (e) {
      toast(String(e), "error");
    }
  }

  /** Native events are removed at the provider once undo is over (declined if they are an invitation). */
  async function deleteEvent(ev: EventDto, onlyThis = false) {
    const { undo } = await api.deleteEvent(ev.uid, onlyThis ? (ev.occurrence ?? null) : null);
    toast(t(ev.invited ? "toast.eventDeclined" : "toast.eventDeleted"), "ok", undo);
    await refresh();
  }

  async function removeViewed() {
    const ev = viewing?.event;
    if (!ev) return;
    // Closes at once: the next invitation can be declined while this one still
    // waits for a running sync; the badge on Sync counts what is under way.
    viewing = null;
    try {
      await deleteEvent(ev);
    } catch (e) {
      toast(String(e), "error");
    }
  }

  async function saveTask(task: TaskDto, allowPlaintext: boolean) {
    const { undo } = await api.saveTask(task, allowPlaintext);
    toast(t(task.uid ? "toast.taskSaved" : "toast.taskCreated"), "ok", undo);
    await refresh();
  }

  async function deleteTask(uid: string) {
    const { undo } = await api.deleteTask(uid);
    toast(t("toast.taskDeleted"), "ok", undo);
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
      const { value: min, undo } = await api.finishTask(task.uid, block);
      cheer("done", anchor);
      const line = t(cheerLine("done"));
      toast(
        min > 0 ? t("toast.finishedWorked", { title: task.title, time: fmtMinutes(min), cheer: line }) : t("toast.finished", { title: task.title, cheer: line }),
        "ok",
        undo,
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
      const { undo } = await api.setEventDone(item.uid, at, !item.done);
      if (!item.done) {
        cheer("done", anchor);
        toast(t("toast.checked", { title: item.title, cheer: t(cheerLine("done")) }), "ok", undo);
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
  const blockDay = (item: CalItem) => (item.day ? parseDay(item.day) : startOfDay(new Date(item.start)));
  const tasksOn = (d: Date) => openTasks.filter((x) => x.day === dayKey(d));
  /** In the focus block's dialog: also the tasks not meant for its day. */
  let focusAll = $state(false);
  /** Picks a task for a focus block (commits it to the block's day and the block), or takes it out again. */
  async function pickForBlock(item: CalItem, task: TaskDto, on: boolean) {
    await commit(task, blockDay(item), on ? item.uid : null);
  }

  async function commit(task: TaskDto, day: Date | null, block: string | null = null) {
    try {
      // For a routine: only this occurrence moves.
      const { undo } = await api.commitTask(task.work_uid, day ? dayKey(day) : null, block);
      toast(day ? t("toast.committed", { title: task.title, day: fmtDay(day) }) : t("toast.uncommitted", { title: task.title }), "ok", undo);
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
      const { undo } = await api.confirmBlock(item.uid, task.work_uid, done);
      toast(t("toast.confirmed"), "ok", undo);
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
      const { undo } = await api.logWork(task.work_uid, new Date(fromLocalInput(from)!), new Date(fromLocalInput(to)!), done);
      logging = null;
      toast(t("toast.logged"), "ok", undo);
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
      const { undo } = await api.splitTask(splitting.task.uid, steps);
      toast(t("toast.split", { n: steps.length }), "ok", undo);
      splitting = null;
    } catch (e) {
      toast(String(e), "error");
    } finally {
      await refresh();
    }
  }

  function editState(item: StateDto | null) {
    stateEdit = item ?? { uid: "", title: "", notes: "", start: startOfDay(new Date()).toISOString(), end: null, rules: [] };
  }

  async function saveState(item: StateDto) {
    const { undo } = await api.saveState(item);
    toast(t("toast.stateSaved"), "ok", undo);
    await refresh();
  }

  async function deleteState(item: StateDto) {
    if (!(await ask(t("state.deleteTitle"), t("state.deleteConfirm", { title: item.title }), t("common.delete"), true))) return;
    try {
      const { undo } = await api.deleteState(item.uid);
      stateEdit = null;
      toast(t("toast.stateDeleted"), "ok", undo);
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
      const left = await api.setCalendar(account, choice);
      endUndo();
      tellLeft(left);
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
    settings = null;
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
      const { check, left } = await api.groupJoin(groupDialog.account, groupDialog.code);
      groupDialog = { ...groupDialog, check };
      toast(t("group.joined", { check }), "ok");
      tellLeft(left);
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

  /** "Not now": this free window stays quiet, on the other devices as well. */
  async function dismissFree() {
    try {
      await api.dismissFreeWindow();
      setAlarms(await api.alarms());
    } catch (e) {
      toast(String(e), "error");
    }
  }

  /** "Take a break": the free window becomes a free-time event, so it is quiet. */
  function takeBreak() {
    if (!alarms.free_window) return;
    const now = new Date();
    const ev = emptyEvent(now, false);
    ev.title = t("alarm.breakTitle");
    ev.end = breakUntil(alarms.free_window[1], now).toISOString();
    editingEvent = ev;
  }

  /** The planning routine of the assistant. */
  function planWithAssistant() {
    planning = false;
    planChat++;
    openPanel("chat");
  }

  async function applyPlan(list: { task: TaskDto; day: Date | null }[]) {
    try {
      for (const { task, day } of list) await api.commitTask(task.work_uid, day ? dayKey(day) : null, null);
      const day = list.find((c) => c.day)?.day;
      toast(day ? tn("toast.planned", list.length, { day: fmtDay(day) }) : t("toast.taskSaved"), "ok");
    } catch (e) {
      toast(String(e), "error");
    } finally {
      await refresh();
    }
  }

  /** Approves changes exactly as they were shown. The only way there, from the review and
   *  from the chat: what sends plain text asks first, also as one of many (rule 1), and the
   *  core refuses what was edited since. Whether it was done. */
  async function approveChanges(list: ReviewItem[]): Promise<boolean> {
    const plain = list.filter((i) => i.exposes_plaintext);
    if (plain.length) {
      const titles = plain.map((i) => `• ${i.title || t("common.untitledPlain")}`).join("\n");
      if (!(await ask(t("review.plainTitle"), `${t("review.plainText")}\n\n${titles}`, t("review.yesApprove"), true, true))) return false;
    }
    return decided(() => api.approve(list, plain.length > 0), "toast.approved", list.length);
  }
  const rejectChanges = (list: ReviewItem[]): Promise<boolean> => decided(() => api.reject(list), "toast.rejected", list.length);

  async function decided(what: () => Promise<void>, done: "toast.approved" | "toast.rejected", n: number): Promise<boolean> {
    try {
      await what();
      toast(tn(done, n), "ok");
      return true;
    } finally {
      // Also after a refusal: then something else is pending than what was shown.
      await refresh();
      reviewItems = await api.review();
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
      settings = null;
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
      endUndo();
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

  /** The provider refused access to the calendar used before: Kaboome's entries stay there. */
  function tellLeft(error: string | null) {
    if (error) tell(t("left.title"), t("left.text", { error }));
  }

  async function chooseCalendar(account: AccountName, choice: CalendarChoice) {
    picking = null;
    try {
      const left = await api.setCalendar(account, choice);
      endUndo();
      toast(t("toast.calendarChosen", { account: accountName(account), calendar: choice.name }), "ok");
      tellLeft(left);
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

  /** Adds a calendar and goes right on to its sign-in. */
  async function addAccount(name: string, provider: Provider) {
    try {
      const id = await api.addAccount(name, provider);
      adding = false;
      await refresh();
      toast(t("toast.accountAdded", { account: accountName(id) }), "ok");
      if (status?.backend !== "Mock") void login(id);
    } catch (e) {
      toast(String(e), "error");
    }
  }
  /** Calendars a group can live in: a further Google calendar that is signed in. */
  const joinable = $derived((status?.accounts ?? []).filter((a) => !a.private && !a.group && a.provider === "google" && (a.email || status?.backend === "Mock")));
  /** `undefined` until it is known: then the choice is not shown yet. */
  let hours = $state<Hours | null | undefined>(undefined);
  async function setHours(next: Hours | null) {
    const before = hours;
    hours = next;
    try {
      await api.setFocusHours(next);
      await refresh();
    } catch (e) {
      hours = before;
      toast(String(e), "error");
    }
  }
  let planner = $state<Planner | null>(null);
  async function setPlanner(next: Planner) {
    if (!planner) return;
    const shown = $state.snapshot(planner);
    planner = next;
    try {
      await api.setPlanner(shown, next);
      await refresh();
    } catch (e) {
      toast(String(e), "error");
      void loadPlanner();
    }
  }
  const loadPlanner = () => api.planner().then((p) => (planner = p)).catch((e) => toast(String(e), "error"));
  function openSettings(tab: SettingsTab = "general") {
    if (status?.open) void loadPlanner();
    if (status?.open) api.focusHours().then((h) => (hours = h)).catch((e) => toast(String(e), "error"));
    accountMenu = false;
    showSide = false;
    settings = tab;
  }
  /** Without a name to go by: the first letter of the personal account. */
  const initial = $derived((status?.accounts.find((a) => a.private)?.email ?? "").slice(0, 1).toUpperCase());

  async function removeAccount(account: AccountName) {
    if (!(await ask(t("side.removeTitle"), t("side.removeConfirm", { account: accountName(account) }), t("side.removeOk"), true))) return;
    try {
      const { warning, notice } = await api.removeAccount(account);
      endUndo();
      toast(t("toast.accountRemoved", { account: accountName(account) }), "ok");
      if (warning) toast(t("toast.cleanupFailed", { error: warning }), "error");
      // Sent invitations that Kaboome lets go of: shown as long as an error, to be read.
      if (notice) toast(notice, "error");
      await refresh();
    } catch (e) {
      toast(String(e), "error");
    }
  }

  function onKey(e: KeyboardEvent) {
    // It has the keyboard to itself (Dialog.svelte).
    if (asking) return;
    if (e.key === "Escape" && searching) {
      searching = null;
      return;
    }
    if (e.key === "Escape") {
      // Dialogs built on Dialog.svelte close themselves.
      if (!dialogOpen) {
        selected = null;
        showSide = false;
      }
      deviceCode = null;
      creating = false;
      accountMenu = false;
    }
    if (onboarding || touring || dialogOpen || showReview || deviceCode || (e.target as HTMLElement).closest("input, textarea, select")) return;
    if (e.key === "t") goToday();
    if (e.key === "ArrowLeft" || e.key === "j") move(-1);
    if (e.key === "ArrowRight" || e.key === "k") move(1);
    if (e.key === "c" || e.key === "e") {
      // The editor takes the focus at once: the key must not land in its title.
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      e.preventDefault();
      add(e.key === "c" ? "task" : "event");
    }
    if (e.key === "a") {
      e.preventDefault();
      toggleChat();
    }
    if (e.key === "/" || (e.key === "f" && (e.metaKey || e.ctrlKey))) {
      e.preventDefault();
      void openSearch();
    }
  }

  // Reload when the visible range changes.
  $effect(() => {
    void range;
    untrack(loadRange);
  });

  // Android's back button: each open layer (menu, popover, dialog) is one history
  // entry, so "back" closes the topmost one; with nothing open it leaves the app.
  const dialogOpen = $derived(!!(editing || editingEvent || viewing || quick || stateEdit || meetingEdit || planning || weekReview || logging || splitting || settings || adding || joining || updates.asking || updates.reading));
  const layers = $derived(
    [
      !!archiveToken, !!asking, updates.asking, updates.reading, askingClaude !== null, askingMcp, !!searching, showSide, !!selected, showReview, editorHint, !!clientSetup, !!deviceCode, !!viewing, !!editing, !!editingEvent,
      !!quick, creating, accountMenu, !!settings, adding, joining, touring, !!stateEdit, !!meetingEdit, planning, weekReview, !!logging, !!splitting,
    ].filter(Boolean).length + mailLayers.depth,
  );
  // A busy dialog can refuse Back, in which case restore its history entry.
  let historyDepth = $state(0);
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
    if (archiveToken) archiveToken = "";
    else if (asking) answer(false);
    else if (updates.asking) void cancelPermission();
    else if (updates.reading) updates.reading = false;
    else if (askingClaude !== null) askingClaude = null;
    else if (askingMcp) askingMcp = false;
    else if (searching) searching = null;
    else if (editingEvent) closeEditor();
    else if (editing) editing = null;
    else if (stateEdit) stateEdit = null;
    else if (meetingEdit) meetingEdit = null;
    else if (logging) logging = null;
    else if (splitting) splitting = null;
    else if (quick) quick = null;
    else if (creating) creating = false;
    else if (accountMenu) accountMenu = false;
    else if (touring) touring = false;
    else if (viewing) viewing = null;
    else if (deviceCode) deviceCode = null;
    else if (clientSetup) clientSetup = null;
    else if (editorHint) editorHint = false;
    else if (showReview) showReview = false;
    else if (selected) selected = null;
    else if (planning) planning = false;
    else if (joining) joining = false;
    else if (adding) adding = false;
    else if (settings) settings = null;
    else if (weekReview) weekReview = false;
    else if (mailLayers.depth) mailLayers.back();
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
    const mqTight = window.matchMedia("(max-width: 1000px)");
    const onTight = () => {
      tight = mqTight.matches;
      if (!tight) showSide = false;
    };
    mqTight.addEventListener("change", onTight);
    api.hasEditor().then(async (h) => {
      hasEditor = h;
      if (!h) deviceModel = await api.deviceModel();
      hasAssistant = h || !!deviceModel?.supported;
    }).catch(() => {});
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
    const unlistenMail = listen<string[]>("mail-checked", (e) => onMailChecked(e.payload));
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
      unlistenMail.then((f) => f());
      unlistenRunning.then((f) => f());
      mq.removeEventListener("change", onNarrow);
      mqTight.removeEventListener("change", onTight);
      unlisten.then((f) => f());
      unlistenShare.then((f) => f());
      unlistenAlarms.then((f) => f());
      unlistenRing.then((f) => f());
      stopRing();
    };
  });
</script>

<svelte:window onkeydown={onKey} onpopstate={onPopState} onpointerupcapture={(e) => (pointer = { x: e.clientX, y: e.clientY })} />

<div class="app">
  {#if onboarding}
    <Setup
      start={setupStart}
      onDone={async () => {
        onboarding = false;
        await refresh();
        if (status?.ready) void sync(true);
        if (setupStart !== "connect" && !tourSeen()) touring = true;
      }}
    />
  {:else}
  <header class="top">
    <div class="brand">
      <img class="logo" src={logoUrl} alt="" />
      <span>Kaboome</span>
      {#if hasMail && !narrow}
        <div class="segmented areas" role="group" aria-label={t("nav.label")}>
          <button class={{ on: !mail }} aria-pressed={!mail} onclick={showCalendar} aria-label={t("main.calendar")} title={t("main.calendar")}><Icon name="calendar" /></button>
          <button class={{ on: mail }} aria-pressed={mail} onclick={openMail} aria-label={mailLabel} title={mailLabel}><Icon name="mail" />{#if fromMail}<b class="badge" aria-hidden="true">{fromMail}</b>{/if}</button>
        </div>
      {/if}
    </div>
    {#if !narrow && !mail}
      <button class="btn" onclick={goToday} aria-label={t("header.todayLabel")} title={t("header.todayKey")}>{t("header.today")}</button>
      <button class="icon-btn" onclick={() => move(-1)} aria-label={view.step === 1 ? t("header.prevDay") : t("header.prevDays", { n: view.step })} title={t("header.prevKey")}><Icon name="left" /></button>
      <button class="icon-btn next" onclick={() => move(1)} aria-label={view.step === 1 ? t("header.nextDay") : t("header.nextDays", { n: view.step })} title={t("header.nextKey")}><Icon name="right" /></button>
    {/if}
    {#if narrow && solo !== "calendar"}
      <h1>{t(solo === "tasks" ? "panels.tasks" : solo === "mail" ? "mail.nav" : "header.assistant")}</h1>
    {:else if mail && !narrow}
      <h1>{t("mail.nav")}</h1>
    {:else if tight}
      <h1>
        <button class="month-btn" onclick={() => (showSide = !showSide)} aria-expanded={showSide} aria-controls="sidebar" aria-label={t("month.open", { month: fmtMonthRange(start, lastShown) })}>
          <span>{fmtMonthRange(start, lastShown)}</span><Icon name="down" size={18} stroke={2.2} />
        </button>
      </h1>
    {:else}
      <h1 aria-live="polite">{fmtMonthRange(start, lastShown)}</h1>
      <span class="weeks">{weeks}</span>
    {/if}
    <span class="spacer"></span>

    {#if narrow && solo === "calendar"}
      <button class="icon-btn todaybtn" onclick={goToday} aria-label={t("header.todayLabel")} title={t("header.todayLabel")}><Icon name="calendar" size={24} /><span aria-hidden="true">{new Date(clock).getDate()}</span></button>
    {/if}
    <button class={["icon-btn", { on: !!searching }]} onclick={() => (searching ? (searching = null) : void openSearch())} aria-label={t("search.open")} title={t("search.openKey")}><Icon name="search" size={21} /></button>
    {#if reviewButton(hasEditor, pending, fromMail)}
      <!-- Changes in the data folder (agents, VS Code) on the desktop, what the assistant proposed on a phone. -->
      <button
        class={["btn review", { attention: pending > 0 }]}
        onclick={openReview}
        aria-label={pending > 0 ? tn("header.review", pending) : t("header.review")}
      >
        {t("header.review")}
        {#if pending > 0}<span class="badge" aria-hidden="true">{pending}</span>{/if}
      </button>
    {/if}
    {#if !narrow && !mail}
      {@render viewSwitch()}
      <button class={["icon-btn", { on: panel.open }]} onclick={() => (panel = { ...panel, open: !panel.open })} aria-pressed={panel.open} aria-label={t("panels.toggle")} title={t("panels.toggle")}><Icon name="panel" size={21} /></button>
    {/if}
    <button class="icon-btn account" onclick={() => (accountMenu = !accountMenu)} aria-haspopup="menu" aria-expanded={accountMenu} aria-label={t("account.menu")} title={t("account.menu")}><span>{#if initial}{initial}{:else}<Icon name="settings" />{/if}</span></button>
  </header>

  {#snippet viewSwitch()}
    <div class="segmented" role="radiogroup" aria-label={t("view.label")}>
      {#each VIEWS as v (v.id)}
        <button role="radio" aria-checked={view.id === v.id} class={{ on: view.id === v.id }} onclick={() => setView(v)}>{t(v.label)}</button>
      {/each}
    </div>
  {/snippet}

  {#if alarms.free_window || alarms.reminders.length || alarms.overrun}
    <div class="alarms" role="alert">
      {#if ringing}
        <div class="alarm ringing">
          <strong>{t("alarm.ringing")}</strong>
          <button class="btn small" onclick={stopRing}>{t("alarm.silence")}</button>
        </div>
      {/if}
      {#if alarms.free_window}
        {const end = $derived(freeEnd(alarms.free_window[1], new Date(clock)))}
        {const today = $derived(tasksOn(alarms.free_day ? parseDay(alarms.free_day) : new Date(clock)))}
        <div class="alarm free">
          <strong><Icon name="clock" />{end === null ? t("alarm.free") : end === "later" ? t("alarm.freeDay") : t("alarm.freeTitle", { time: fmtTime(end) })}</strong>
          <span>{t("alarm.freeBody")}</span>
          <span class="picks">
            {#each today.slice(0, 4) as task (task.work_uid)}
              <button class="btn small primary" onclick={(e) => startTask({ uid: task.work_uid, title: task.title }, (e.currentTarget as HTMLElement).getBoundingClientRect())}>{task.title}</button>
            {:else}
              <span class="muted">{t("alarm.nothingToday")}</span>
            {/each}
            <button class="btn small" onclick={takeBreak}>{t("alarm.freeTime")}</button>
            <button class="btn small" onclick={dismissFree} title={t("alarm.notNowHint")}>{t("alarm.notNow")}</button>
          </span>
        </div>
      {/if}
      {#if alarms.overrun}
        {const o = $derived(alarms.overrun)}
        <div class="alarm">
          <strong><Icon name="clock" />{o.task}</strong>
          <span>{t("alarm.overrunBody", { mins: o.estimate_min })}</span>
          <span class="picks">
            <!-- svelte-ignore a11y_autofocus -->
            <button class="btn small primary" autofocus onclick={() => overrunMore(5)}>{t("alarm.more5")}</button>
            <button class="btn small" onclick={() => overrunMore(15)}>{t("alarm.more15")}</button>
            <button class="btn small" onclick={(e) => finishTask({ uid: o.task_uid, title: o.task }, (e.currentTarget as HTMLElement).getBoundingClientRect())}>{t("alarm.overrunDone")}</button>
            <button class="btn small" onclick={() => overrunMore(null)}>{t("alarm.mute")}</button>
          </span>
        </div>
      {/if}
      {#each alarms.reminders as a (a.task_uid + a.key + a.at)}
        <div class="alarm">
          <strong><Icon name="bell" />{a.task}</strong>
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

  <UpdateBanner {openPage} />
  <ReleaseBanner events={unconfirmed} onDone={refresh} />
  <MeetingBanner {meetings} onAnswer={answerMeeting} onOpen={moveMeeting} onChoose={chooseMeetingTime} />
  <EndlessBreak {items} onEnd={endBreak} />

  <div class="main">
    {#if showSide}
      <div class="side-backdrop" role="presentation" onclick={() => (showSide = false)}></div>
    {/if}
    <aside class={["side", { open: showSide }]} hidden={show.mail} id="sidebar" aria-label={t("side.label")}>
      {#if !narrow}
        <button class="btn tonal create" onclick={() => (creating = true)} aria-haspopup="menu" aria-expanded={creating} title={t("side.newEventKey")} disabled={!status?.open}><Icon name="plus" size={24} />{t("create.open")}</button>
      {/if}
      {#if narrow}
        <section class="viewpick">
          <h3>{t("view.label")}</h3>
          {@render viewSwitch()}
        </section>
      {/if}
      <MiniMonth {start} days={view.days} now={new Date(clock)} big={narrow} onPick={goTo} />

      <section aria-labelledby="cal-title">
        <div class="calhead">
          <h3 id="cal-title">{t("side.calendars")}</h3>
          <button class="icon-btn" onclick={() => { showSide = false; adding = true; }} disabled={!status?.open} aria-label={t("side.addCalendar")} title={t("side.addCalendar")}><Icon name="plus" size={18} /></button>
        </div>
        <ul class="cals">
          {#each [...(status?.accounts ?? []).map((a) => ({ id: a.account, note: a.expired ? t("side.expired") : status?.backend === "Mock" ? "" : !a.email ? t("side.notSignedIn") : a.needs_calendar ? t("side.chooseCalendar") : "" })), ...(status?.open ? [{ id: STATES, note: "" }] : [])] as c (c.id)}
            <li>
              <label style={accountStyle(c.id)}>
                <input type="checkbox" checked={!hidden[c.id]} onchange={() => (hidden[c.id] = !hidden[c.id])} />
                <span>{accountName(c.id)}{#if c.id === STATES && activeStates.length}<small>{t("side.statesNow", { names: activeStates.join(", ") })}</small>{/if}</span>
              </label>
              {#if c.note}<button class="note" onclick={() => openSettings("calendars")}>{c.note}</button>{/if}
            </li>
          {/each}
        </ul>
      </section>
      <div class="sideend">
        {#if status}
        <button class="sync" onclick={() => sync(false)} disabled={syncing || !status.open} aria-busy={syncing || bgSyncing} aria-label={syncing ? t("header.syncing") : t("header.syncLabel")} title={status.backend === "-" ? t("side.notConnected") : status.backend}>
          <span class={{ spin: syncing || bgSyncing }}><Icon name="sync" size={17} /></span>
          {syncing ? t("header.syncing") : lastSync ? t("side.lastSyncAt", { time: fmtTime(lastSync) }) : t("side.neverSynced")}
          {#if changes.changed + changes.waiting > 0}
            <span class="badge" title={tn("header.unsynced", changes.changed + changes.waiting)} aria-hidden="true">{changes.changed + changes.waiting}</span>
          {/if}
        </button>
        {/if}
        <div class="about">
          {#if version}
            <button onclick={() => openPage(versionUrl(version!))} title={t(version.commit ? "side.versionCommit" : "side.versionNotes")} aria-label={`Kaboome ${versionLabel(version)}. ${t(version.commit ? "side.versionCommit" : "side.versionNotes")}`}>Kaboome {versionLabel(version)}</button>
            <span aria-hidden="true">·</span>
          {/if}
          <button onclick={() => openPage(REPOSITORY)} title={t("side.github")} aria-label={t("side.github")}>GitHub</button>
          {#if updates.status?.newer}
            <button class="newer" onclick={() => { showSide = false; openHint(openPage).catch((e) => toast(String(e), "error")); }}><i aria-hidden="true"></i>{t("update.hint", { version: updates.status.newer.version })}</button>
          {/if}
        </div>
      </div>
    </aside>

    {#if show.mail}
      <MailView mobile={android} waiting={fromMail} {refresh} onReview={openReview}
        onTask={task => editing = { ...emptyTask(), ...task }}
        onEvent={(title, begin, end, link) => {
          const event = emptyEvent(begin, false);
          if (end && end > begin) event.end = end.toISOString();
          editingEvent = { ...event, title: title.replace(/[\p{Cc}\p{Cf}]/gu, " ").trim(), notes: link };
        }} />
    {/if}
    {#if show.calendar}
    <main class="cal" aria-label={t("main.calendar")}>
      <div class="card">
      {#if status && !status.open}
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
          {draft}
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
      </div>
    </main>
    {/if}
    {#if status?.open}
      <section class={["panel", { wide: !show.calendar }]} hidden={!show.tasks && !show.chat} aria-label={t(show.chat ? "header.assistant" : "panels.tasks")}>
        {#if !narrow}
          <div class="panel-head">
            {#if hasEditor}
              <div class="segmented" role="group" aria-label={t("panels.toggle")}>
                <button class={{ on: show.tasks }} aria-pressed={show.tasks} onclick={() => openPanel("tasks")}>{t("panels.tasks")}</button>
                <button class={{ on: show.chat }} aria-pressed={show.chat} onclick={() => openPanel("chat")} title={t("header.assistantKey")}>{t("header.assistant")}</button>
              </div>
            {:else}
              <h2>{t("panels.tasks")}</h2>
            {/if}
            <button class={["icon-btn", { on: panel.wide }]} aria-pressed={panel.wide} onclick={() => (panel = { ...panel, wide: !panel.wide })} aria-label={t(panel.wide ? "panels.shrink" : "panels.expand")} title={t(panel.wide ? "panels.shrink" : "panels.expand")}><Icon name="expand" size={18} /></button>
          </div>
        {/if}
        {#if show.tasks}
          <div class="tasks">
            {#if narrow}
              <button class="plancard" onclick={() => (planning = true)}><span><strong>{t("plan.title")}</strong>{t("plan.card")}</span><Icon name="forward" size={22} /></button>
            {/if}
            <TaskList
              tasks={openTasks}
              {clock}
              onEdit={(task) => (editing = task)}
              onNew={() => add("task", { x: window.innerWidth - 760, y: 200 })}
              onStart={(task, at) => startTask({ uid: task.work_uid, title: task.title }, at)}
              onPause={(task) => pauseTask(task.title)}
              onDone={toggleDone}
              onCommit={commit}
              onLog={startLog}
              onSplit={startSplit}
              onStep={async (task, key, delta) => {
                await api.checkLine(task.work_uid, key, delta);
                await refresh();
              }}
              onLeft={async (task, key, minutes) => {
                await api.setLineRemaining(task.work_uid, key, minutes);
                await refresh();
              }}
              onError={(m) => toast(m, "error")}
            />
            {#if narrow}<button class="btn text" onclick={() => (weekReview = true)}>{t("week.title")}</button>{/if}
          </div>
          {#if !narrow}
            <div class="panel-foot"><button class="btn primary" onclick={() => (planning = true)}>{t("plan.title")}</button><button class="btn text" onclick={() => (weekReview = true)}>{t("week.open")}</button></div>
          {/if}
        {/if}
        {#if hasAssistant && chatUsed}
          <ChatPanel
            backend={agentBackend}
            chosen={agentModel}
            onChoose={chooseModel}
            plan={planChat}
            shown={show.chat}
            onProposals={async () => {
              await refresh();
              reviewItems = await api.review();
            }}
            fill={!show.calendar}
            onLink={openChatLink}
            pending={reviewItems}
            onApprove={approveChanges}
            onReject={rejectChanges}
            onReview={openReview}
          />
        {/if}
      </section>
    {/if}
  </div>

  {#if narrow && status?.open}
    <nav class="tabs" aria-label={t("nav.label")}>
      {#each [["calendar", "calendar", "main.calendar"], ["tasks", "task", "panels.tasks"], ...(hasAssistant ? [["chat", "chat", "header.assistant"]] : []), ...(hasMail ? [["mail", "mail", "mail.nav"]] : [])] as [id, icon, label] (id)}
        <button class={{ on: solo === id }} aria-current={solo === id ? "page" : undefined} aria-label={id === "mail" ? mailLabel : undefined} onclick={() => (solo = id as typeof solo)}>
          <span><Icon name={icon as "task"} size={22} />{#if id === "mail" && fromMail}<b class="badge" aria-hidden="true">{fromMail}</b>{/if}</span>{t(label as "panels.tasks")}
        </button>
      {/each}
    </nav>
    {#if solo === "calendar" || solo === "tasks"}
      <button class="fab" onclick={() => (solo === "tasks" ? add("task") : (creating = true))} aria-label={t(solo === "tasks" ? "tasks.add" : "create.open")}><Icon name="plus" size={26} stroke={2.2} /></button>
    {/if}
  {/if}

  {/if}

  {#if selected && selected.item.kind === "block" && !selected.item.task_uid}
    {const item = $derived(selected.item)}
    {const day = $derived(blockDay(item))}
    {const onDay = $derived(tasksOn(day))}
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
          {const inBlock = $derived(task.block === item.uid && task.day === dayKey(day))}
          <div class={["focusrow", { picked: inBlock }]}>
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
        {#if item.pinned}
          <div class="muted">{t("focus.pinned")} <button class="link small danger" onclick={() => removeFocus(item.uid)}>{t("focus.remove")}</button></div>
        {/if}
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

  {#if accountMenu}
    <div class="pop-backdrop" role="presentation" onclick={() => (accountMenu = false)}></div>
    <div class="createmenu accountmenu" role="menu" aria-label={t("account.menu")}>
      <!-- svelte-ignore a11y_autofocus -->
      <button role="menuitem" autofocus onclick={() => openSettings()}><Icon name="settings" />{t("settings.title")}</button>
      <button role="menuitem" onclick={() => { theme.set(theme.shown === "dark" ? "light" : "dark"); accountMenu = false; }}><Icon name="moon" />{t(theme.shown === "dark" ? "account.light" : "account.dark")}</button>
      {#if status?.open}
        <button role="menuitem" onclick={() => { accountMenu = false; void showDeviceCode(); }}><Icon name="devices" />{t("account.device")}</button>
      {/if}
      <button role="menuitem" onclick={() => { accountMenu = false; showCalendar(); touring = true; }}><Icon name="help" />{t("account.tour")}</button>
    </div>
  {/if}

  {#if settings}
    <Settings tab={settings} tabs={["general", "calendars", hasAssistant ? "assistant" : "planning", "devices"]} content={settingsPage} onTab={(x) => (settings = x)} onClose={() => (settings = null)} />
  {/if}

  {#if adding}
    <AddCalendar
      canContext={contextAccounts.length > 0}
      onAdd={addAccount}
      onJoin={() => { adding = false; joining = true; }}
      onContext={() => { adding = false; openSettings("calendars"); void pickContextAccount(contextAccounts[0].account); }}
      onClose={() => (adding = false)}
    />
  {/if}

  {#if joining}
    <Dialog label={t("join.title")} title={t("join.title")} width={480} onClose={() => (joining = false)}>
      {#if joinable.length}
        <p class="lead">{t("join.which")}</p>
        {#each joinable as a (a.account)}
          <button class="pickrow" onclick={() => { joining = false; groupDialog = { kind: "join", account: a.account, code: "", check: "" }; }}><i class="dot" style={accountStyle(a.account)} aria-hidden="true"></i><span>{accountName(a.account)}<small>{a.email ?? ""}</small></span><Icon name="right" size={18} /></button>
        {/each}
      {:else}
        <p class="lead">{t("join.none")}</p>
        <button class="btn tonal left" onclick={() => { joining = false; adding = true; }}>{t("join.add")}</button>
      {/if}
    </Dialog>
  {/if}

  {#if touring && !onboarding}
    <Tour {narrow} onClose={() => (touring = false)} />
  {/if}

  {#if creating}
    <div class="pop-backdrop dim" role="presentation" onclick={() => (creating = false)}></div>
    <div class="createmenu" role="menu" aria-label={t("create.open")}>
      {#each [["event", "calendar", "side.newEvent", "create.event"], ["task", "task", "side.newTask", "create.task"], ["focus", "focus", "strip.focus", "create.focus"], ["state", "home", "strip.state", "create.state"]] as [type, icon, name, hint], i (type)}
        <!-- svelte-ignore a11y_autofocus -->
        <button role="menuitem" class={type} autofocus={i === 0} onclick={() => add(type as QuickType)}>
          <span class="ic"><Icon name={icon as "task"} /></span>
          <span><strong>{t(name as "strip.state")}</strong><small>{t(hint as "create.state")}</small></span>
        </button>
      {/each}
    </div>
  {/if}

  {#if viewing}
    {const ev = $derived(viewing.event)}
    <EventCard
      event={ev}
      at={viewing.at}
      onEdit={() => editEvent(ev)}
      onDelete={() => deleteViewed(ev)}
      onRemoveNative={removeViewed}
      onError={(m) => toast(m, "error")}
      onClose={() => (viewing = null)}
    />
  {/if}

  {#if quick}
    <QuickAdd
      {...quick}
      onSaveEvent={(e) => saveEvent(e, false)}
      onSaveTask={(x) => saveTask(x, false)}
      onSaveFocus={saveFocus}
      onSaveState={saveState}
      onMoreEvent={(e) => { quick = null; editEvent(e); }}
      onMoreTask={(x) => { quick = null; editing = x; }}
      onMoreState={(x) => { quick = null; stateEdit = x; }}
      onDraft={(d) => (draft = d)}
      onClose={() => (quick = null)}
    />
  {/if}

  {#if planning}
    <PlanDay tasks={openTasks} onApply={applyPlan} onAssistant={hasAssistant ? planWithAssistant : undefined} onClose={() => (planning = false)} />
  {/if}

  {#if weekReview}
    <WeekReview
      version={items}
      onFollowUp={(item, at) => { weekReview = false; selectItem(item, at); }}
      onError={(m) => toast(m, "error")}
      onClose={() => (weekReview = false)}
    />
  {/if}

  {#if deviceCode}
    <div class="hint-backdrop" role="presentation" onclick={() => (deviceCode = null)}></div>
    <div class="hint" role="dialog" aria-modal="true" aria-labelledby="device-title">
      <h2 id="device-title">{t("device.title")}</h2>
      <p>{t("device.how")}</p>
      <p><strong>{t("device.warnStrong")}</strong> {t("device.warn")}</p>
      <Qr device />
      <p class="muted">{t("device.qrClient")}</p>
      <output class="code" aria-label={t("common.recoveryCode")}>{deviceCode}</output>
      <div class="row">
        <button class="btn" onclick={() => navigator.clipboard.writeText(deviceCode ?? "").catch(() => {})}>{t("common.copy")}</button>
        <span class="spacer"></span>
        <button class="btn primary" onclick={() => (deviceCode = null)}>{t("common.done")}</button>
      </div>
    </div>
  {/if}

  {#if clientSetup}
    {const p = $derived(clientSetup.provider)}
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
    {const log = $derived(logging)}
    <Dialog label={t("log.title", { title: log.task.title })} title={t("log.title", { title: log.task.title })} width={480} onClose={() => (logging = null)} onSubmit={saveLog}>
      <section class="stack"><h3>{t("log.from")}</h3><MomentField value={log.from} label={t("log.from")} onChange={(v) => (log.from = v)} /></section>
      <section class="stack"><h3>{t("log.to")}</h3><MomentField value={log.to} label={t("log.to")} onChange={(v) => (log.to = v)} /></section>
      <label class="checkline"><input type="checkbox" bind:checked={log.done} /> {t("log.done")}</label>
      {#snippet footer()}
        <button class="btn text" onclick={() => (logging = null)}>{t("common.cancel")}</button>
        <button class="btn primary" onclick={saveLog}>{t("log.save")}</button>
      {/snippet}
    </Dialog>
  {/if}

  {#if splitting}
    {const split = $derived(splitting)}
    {const enough = $derived(split.steps.filter((x) => x.title.trim()).length >= 2)}
    <Dialog label={t("split.title", { title: split.task.title })} title={t("split.title", { title: split.task.title })} width={520} onClose={() => (splitting = null)} onSubmit={() => enough && saveSplit()}>
      <p class="lead">{t("split.hint")}</p>
      {#each split.steps as step, i (i)}
        <div class="checkline">
          <input class="grow" placeholder={t("split.step", { n: i + 1 })} aria-label={t("split.step", { n: i + 1 })} bind:value={step.title} />
          <input type="number" min="5" step="5" style="width: 5em" aria-label={t("split.minutes")} bind:value={step.min} /> min
        </div>
      {/each}
      <button class="btn text left" onclick={() => (split.steps = [...split.steps, { title: "", min: 30 }])}>{t("split.add")}</button>
      {#snippet footer()}
        <button class="btn text" onclick={() => (splitting = null)}>{t("common.cancel")}</button>
        <button class="btn primary" onclick={saveSplit} disabled={!enough}>{t("split.save")}</button>
      {/snippet}
    </Dialog>
  {/if}

  {#if stateEdit}
    <StateEditor item={stateEdit} routines={recurringTasks} onSave={saveState} onDelete={deleteState} onClose={() => (stateEdit = null)} />
  {/if}

  {#if meetingEdit}
    <MeetingEditor
      item={meetingEdit}
      onSaved={async () => {
        toast(t("meeting.saved"), "ok");
        await refresh();
      }}
      onEnd={endMeeting}
      onFreeBusy={setFreeBusy}
      onClose={() => (meetingEdit = null)}
    />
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
    <div class="hint-backdrop" role="presentation" onclick={() => (searching = null)}></div>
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
          const first = searching?.query.trim() ? searching.hits[0] : upcoming[0];
          if (e.key === "Enter" && first) jumpTo(first);
        }}
      />
      {#if !searching.query.trim() && upcoming.length}<h3>{t("search.upcoming")}</h3>{/if}
      <ul aria-label={t("search.results")}>
        {#each searching.query.trim() ? searching.hits : upcoming as h (h.kind + h.uid + h.start)}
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
    <Dialog role="alertdialog" label={asking.title} title={asking.title} width={480} above onClose={() => answer(false)}>
      <p class="lead asked">{asking.text}</p>
      {#snippet footer()}
        {#if !asking?.notice}
          <button class="btn text" {@attach focusIfCareful} onclick={() => answer(false)}>{t("common.cancel")}</button>
        {/if}
        <!-- svelte-ignore a11y_autofocus -->
        <button class={["btn primary", { danger: asking?.danger }]} autofocus onclick={() => answer(true)}>{asking?.ok}</button>
      {/snippet}
    </Dialog>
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

  {#if archiveToken && status?.open}
    {#key archiveToken}
      <ArchivePreview token={archiveToken} close={ok => {
        archiveToken = "";
        if (ok) toast(t("mail.archived"), "ok");
      }} />
    {/key}
  {/if}

  {#if editingEvent}
    <EventEditor event={editingEvent} deleting={deletingEvent} meeting={!!meetingOf(meetings, editingEvent.uid)} onMeeting={openMeeting} onSave={saveEvent} onDelete={deleteEvent} onClose={closeEditor} />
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
      items={reviewItems}
      onApprove={approveChanges}
      onReject={rejectChanges}
      onClose={() => (showReview = false)}
    />
  {/if}

  <Cheer />
  <div class="toasts" role="status" aria-live="polite">
    {#each toasts as t (t.id)}
      <div class="toast {t.kind}" role={t.kind === "error" ? "alert" : undefined}><span>{t.text}</span>{#if t.undo !== null}<button onclick={() => { void undoAction(t.undo!); dismiss(t.id); }}>{undoLabel}</button>{/if}</div>
    {/each}
  </div>
</div>

{#if askingClaude !== null}<ClaudeConsent onYes={() => chooseModel("claude", askingClaude ?? "default", true)} onClose={() => (askingClaude = null)} />{/if}
{#if askingMcp}<McpConsent onYes={() => allowMcp(true)} onClose={() => (askingMcp = false)} />{/if}

{#snippet settingsPage(tab: SettingsTab)}
  {#if tab === "general"}
    <SettingRow title={t("side.language")} hint={t("settings.languageHint")} stacked>
      <div class="segmented" role="radiogroup" aria-label={t("side.language")}>
        {#each LOCALES as l (l.id)}<button role="radio" aria-checked={i18n.locale === l.id} class={{ on: i18n.locale === l.id }} onclick={() => i18n.set(l.id)} lang={l.id}>{l.label}</button>{/each}
      </div>
    </SettingRow>
    <SettingRow title={t("theme.title")} hint={t("settings.themeHint")} stacked>
      <div class="segmented" role="radiogroup" aria-label={t("theme.title")}>
        {#each THEMES as x (x)}<button role="radio" aria-checked={theme.choice === x} class={{ on: theme.choice === x }} onclick={() => theme.set(x)}>{t(`theme.${x}`)}</button>{/each}
      </div>
    </SettingRow>
    {#if status?.open}
      <SettingRow title={t("device.ring")} hint={t("device.ringHint")}>
        <input type="checkbox" class="switch" checked={deviceRings} onchange={(e) => setDeviceRings(e.currentTarget.checked)} aria-label={t("device.ring")} />
      </SettingRow>
    {/if}
    {#if status?.open && hours !== undefined}
      <div class="hoursrow"><strong>{t("hours.title")}</strong><FocusHours value={hours} onChange={setHours} /></div>
    {/if}
    <UpdateSettings onResult={toast} />
    <SettingRow title={t("settings.blocks")} stacked>
      <div class="legend" aria-label={t("side.legend")}>
        <span><i class="sw block-focus" aria-hidden="true"></i>{t("side.legendFocus")}</span>
        <span><i class="sw block-worked" aria-hidden="true"><Icon name="check" size={13} stroke={2.6} /></i>{t("side.taskWorked")}</span>
        <span><i class="sw block-missed" aria-hidden="true"></i>{t("side.taskMissed")}</span>
      </div>
    </SettingRow>
  {:else if tab === "calendars"}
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
              {accountName(a.account)}{#if a.group} <span class="chip"><Icon name="people" size={13} />{t("side.group")}</span>{/if}
              <small>{t(a.provider === "outlook" ? "side.outlook" : "side.google")} · {a.email ?? t("side.notSignedIn")}{#if a.expired}<span class="expired"> · {t("side.expired")}</span>{/if}</small>
            </span>
          </label>
          {#if a.email}
            <button
              class={["calpick", { needs: a.needs_calendar }]}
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
                <button class="link small" onclick={() => { settings = null; groupDialog = { kind: "join", account: a.account, code: "", check: "" }; }}>{t("side.join")}</button>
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
            <button class="link small" onclick={() => { settings = null; editState(null); }} aria-label={t("side.addState")} title={t("side.addState")}>+</button>
          </div>
        </li>
      {/if}
    </ul>
    <button class="btn tonal addcal" onclick={() => { settings = null; adding = true; }} disabled={!status?.open}><Icon name="plus" size={18} />{t("side.addCalendar")}</button>
    {#if status?.open}
      <h4>{t("meeting.list")}</h4>
      <p class="muted ctx-hint">{t("meeting.listHint")}</p>
      <ul class="ctxlist">
        {#each meetings as m (m.uid)}
          {const next = $derived(m.weeks?.find((w) => w.start && Date.parse(w.start) > clock)?.start)}
          <li>
            <button class="link meet" onclick={() => { settings = null; meetingEdit = m; }}>{m.title}</button>
            <span class="muted">{m.paused ? t("meeting.paused") : !m.sends ? t("meeting.waiting") : next ? t("meeting.nextAt", { when: `${fmtDayMonth(new Date(next))}, ${fmtTime(new Date(next))}` }) : ""}</span>
          </li>
        {/each}
      </ul>
      <button class="btn tonal addcal" onclick={newMeeting}><Icon name="plus" size={18} />{t("meeting.add")}</button>
      <h4>{t("ctx.title")}</h4>
      <p class="muted ctx-hint">{t("ctx.hint")}</p>
      <ul class="ctxlist">
        {#each contextCals as c (c.id)}
          <li>
            <span class="ctxname" title={c.fetched ? t("ctx.fetched", { when: new Date(c.fetched).toLocaleString() }) : ""}>{c.name}</span>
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
                {const taken = $derived(contextCals.some((x) => x.account === newContext?.account && x.calendar === c.id))}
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
  {:else if tab === "planning"}
    {#if status?.open && planner}<PlannerSettings value={planner} onChange={setPlanner} />{/if}
  {:else if tab === "assistant" && !hasEditor}
    {#if status?.open && planner}<PlannerSettings value={planner} onChange={setPlanner} />{/if}
    <SettingRow title={t("settings.deviceModel")} hint={deviceModel?.stage === "ready" ? t("settings.deviceModelHint", { size: gigabytes(deviceModel.bytes) }) : t("settings.deviceModelAbsent")}>
      {#if deviceModel?.stage === "ready"}<button class="btn text" onclick={deleteModel}>{t("settings.deviceDelete")}</button>{/if}
    </SettingRow>
  {:else if tab === "assistant"}
    {#if status?.open && planner}<PlannerSettings value={planner} onChange={setPlanner} />{/if}
    <SettingRow title={t("settings.backend")} hint={t(agentBackend === "claude" ? "settings.backendClaude" : "settings.backendLocal")}>
      <button class="btn text" onclick={() => { settings = null; openPanel("chat"); }} disabled={!status?.open}>{t("settings.chooseModel")}</button>
    </SettingRow>
    {#if status?.open}<McpSettings version={mcpVersion} onAsk={() => (askingMcp = true)} onDeny={() => allowMcp(false)} />{/if}
    <SettingRow title={t("header.vscode")} hint={t("settings.vscodeHint")}>
      <button class="btn text" onclick={() => { settings = null; void openEditor(); }} title={t("header.vscodeTitle")} disabled={!status?.open}>{t("header.vscode")}</button>
    </SettingRow>
    {#if status}<SettingRow title={t("settings.folder")} hint={status.dir}><span></span></SettingRow>{/if}
    <p class="muted">{t("settings.model")}</p>
  {:else if status?.open}
    <SettingRow title={t("settings.addDevice")} hint={t("settings.addDeviceHint")}><button class="btn text" onclick={() => { settings = null; void showDeviceCode(); }}>{t("settings.show")}</button></SettingRow>
    <SettingRow title={t("settings.rotate")} hint={t("settings.rotateHint")}><button class="btn text" onclick={() => { settings = null; void rotateOwnKey(); }} disabled={rotating}>{t("settings.create")}</button></SettingRow>
    <SettingRow title={t("settings.rekey")} hint={t("settings.rekeyHint")}><button class="btn text" onclick={() => { settings = null; keyDialog = { kind: "rekey", value: "" }; }}>{t("settings.enter")}</button></SettingRow>
  {/if}
{/snippet}

<style>
  .app {
    display: flex;
    flex-direction: column;
    height: 100%;
  }
  .top {
    flex: none;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 16px;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 12px;
    flex: none;
    min-width: 240px;
    padding-left: 4px;
    font-size: 21px;
    font-weight: 600;
    letter-spacing: -0.3px;
  }
  .logo {
    width: 36px;
    height: 36px;
    flex: none;
  }
  .top .btn {
    white-space: nowrap;
  }
  .top .next {
    margin-left: -8px;
  }
  .top .icon-btn.on {
    color: var(--accent);
  }
  h1 {
    margin: 0;
    font-size: 22px;
    font-weight: 600;
    letter-spacing: -0.3px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .areas {
    margin-left: auto;
    padding: 3px;
  }
  .areas > button {
    width: 44px;
    padding: 0;
    display: grid;
    place-items: center;
  }
  .areas > button.on {
    color: var(--accent);
  }
  .weeks {
    color: var(--text-soft);
    white-space: nowrap;
    padding-top: 3px;
  }
  .spacer {
    flex: 1;
  }
  .review.attention {
    border-color: var(--warn);
    background: var(--warn-soft);
    color: var(--warn);
  }
  .badge {
    display: inline-block;
    background: var(--warn);
    color: var(--bg);
    border-radius: 999px;
    padding: 0 7px;
    margin-left: 6px;
    font-size: 12px;
    font-weight: 600;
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
    gap: 12px;
    min-height: 0;
    padding: 0 12px 12px;
  }
  .create {
    display: flex;
    align-items: center;
    gap: 12px;
    align-self: flex-start;
    flex: none;
    min-height: 56px;
    border-radius: 18px;
    padding: 0 22px 0 18px;
    font-size: 16px;
  }
  .createmenu {
    position: fixed;
    z-index: 21;
    left: 16px;
    top: 72px;
    width: 320px;
    padding: 8px;
    background: var(--surface);
    border-radius: var(--radius-card);
    box-shadow: var(--shadow);
  }
  .createmenu button {
    display: flex;
    align-items: center;
    gap: 14px;
    width: 100%;
    min-height: 60px;
    border: 0;
    border-radius: var(--radius);
    background: none;
    padding: 8px 14px;
    text-align: left;
  }
  .createmenu button:hover {
    background: var(--bg-hover);
  }
  .createmenu .ic {
    width: 40px;
    height: 40px;
    flex: none;
    border-radius: 14px;
    display: grid;
    place-items: center;
    background: color-mix(in srgb, var(--cal-0) var(--tint), var(--surface));
    color: color-mix(in srgb, var(--cal-0) var(--ink), var(--text));
  }
  .createmenu .task .ic {
    background: color-mix(in srgb, var(--cal-1) var(--tint), var(--surface));
    color: color-mix(in srgb, var(--cal-1) var(--ink), var(--text));
  }
  .createmenu .focus .ic {
    background: var(--task-free-bg);
    color: var(--task-free-text);
  }
  .createmenu .state .ic {
    background: var(--state-bg);
    color: var(--state-text);
  }
  .accountmenu {
    left: auto;
    right: 16px;
    top: 66px;
    width: 288px;
  }
  .accountmenu button {
    min-height: 48px;
    font-weight: 500;
  }
  .account span {
    width: 36px;
    height: 36px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: color-mix(in srgb, var(--cal-1) var(--tint), var(--surface));
    color: color-mix(in srgb, var(--cal-1) var(--ink), var(--text));
    font-size: 15px;
    font-weight: 700;
  }
  .hoursrow {
    padding: 16px 0;
    border-bottom: 1px solid var(--line);
  }
  .hoursrow strong {
    display: block;
    margin-bottom: 10px;
    font-size: 15px;
    font-weight: 600;
  }
  .calhead {
    display: flex;
    align-items: center;
    padding-left: 8px;
  }
  .calhead h3 {
    flex: 1;
    margin: 0;
    font-size: 14px;
  }
  .cals {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .cals li {
    display: flex;
    align-items: center;
    border-radius: var(--radius);
  }
  .cals li:hover {
    background: var(--bg-hover);
  }
  .cals label {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 12px;
    min-height: 40px;
    padding: 4px 8px;
    font-weight: 500;
    cursor: pointer;
  }
  .cals input {
    width: 20px;
    height: 20px;
    margin: 0;
    flex: none;
    accent-color: var(--acc);
  }
  .cals small {
    display: block;
    font-weight: 400;
    font-size: 12px;
    color: var(--text-soft);
  }
  .note {
    border: 0;
    background: none;
    padding: 6px 8px;
    font-size: 12px;
    font-weight: 600;
    color: var(--danger);
    text-align: right;
  }
  .sideend {
    margin-top: auto;
  }
  .about {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0 6px;
    padding: 0 8px;
    font-size: 12px;
    color: var(--text-soft);
  }
  .about button {
    min-height: 28px;
    border: 0;
    background: none;
    padding: 0;
    font-size: inherit;
    color: inherit;
  }
  .about .newer {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-weight: 600;
    color: var(--accent);
  }
  .newer i {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--accent);
  }
  .about button:hover {
    text-decoration: underline;
  }
  .addcal {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    margin: 12px 0 20px;
  }
  .pickrow {
    display: flex;
    align-items: center;
    gap: 14px;
    width: 100%;
    min-height: 56px;
    border: 0;
    border-radius: var(--radius);
    background: var(--bg-hover);
    padding: 8px 16px;
    text-align: left;
    font-weight: 600;
  }
  .pickrow span {
    flex: 1;
  }
  .pickrow small {
    display: block;
    font-weight: 400;
    color: var(--text-soft);
  }
  .createmenu strong {
    display: block;
    font-weight: 600;
    font-size: 15px;
  }
  .createmenu small {
    font-size: 13px;
    color: var(--text-soft);
  }
  .plancard {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 12px;
    border: 0;
    border-radius: 24px;
    background: var(--accent-soft);
    color: var(--on-accent-soft);
    padding: 16px 20px;
    margin-bottom: 12px;
    text-align: left;
  }
  .plancard span {
    flex: 1;
  }
  .plancard strong {
    display: block;
    font-size: 18px;
    font-weight: 600;
  }
  .stack {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .stack h3 {
    margin: 0;
    color: var(--text-soft);
  }
  .lead {
    margin: 0;
    color: var(--text-soft);
    line-height: 1.5;
  }
  /* A question may show an address or a list. */
  .asked {
    white-space: pre-line;
    overflow-wrap: anywhere;
  }
  .checkline {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .checkline .grow {
    flex: 1;
    min-width: 0;
  }
  .left {
    align-self: flex-start;
  }
  .side {
    width: 244px;
    flex: none;
    padding: 4px 8px 0 4px;
    display: flex;
    flex-direction: column;
    gap: 18px;
    overflow-y: auto;
    scrollbar-width: thin;
  }
  h3 {
    margin: 0 0 6px;
    font-size: 13px;
    font-weight: 600;
  }
  .muted {
    color: var(--text-soft);
    font-size: 13px;
  }
  .alarms {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin: 0 12px 12px;
    padding: 12px 18px;
    border-radius: 20px;
    background: var(--danger-soft);
  }
  .alarm {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px;
  }
  .alarm strong {
    display: inline-flex;
    align-items: center;
    gap: 8px;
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
  /* ▶ / ⏸ next to an open task: always there, also on phones (no hover). */
  .tt {
    font-size: 13px;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .meta {
    font-size: 11px;
    color: var(--text-soft);
  }
  .dot {
    width: 12px;
    height: 12px;
    border-radius: 4px;
    display: inline-block;
    flex: none;
  }
  .dot {
    background: var(--acc, var(--cal-0));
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
  h4 {
    margin: 8px 0 4px;
    font-size: 15px;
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
  .acc {
    padding: 14px 0;
    border-bottom: 1px solid var(--line);
    row-gap: 6px;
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
    font-size: 13px;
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
    min-height: 32px;
    padding: 4px 0;
  }
  .acc label > span {
    display: flex;
    flex-direction: column;
    font-size: 15px;
    font-weight: 600;
  }
  .acc small {
    color: var(--text-soft);
    font-weight: 400;
    font-size: 13px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .acc label > span {
    min-width: 0;
    align-items: flex-start;
  }
  .legend {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-top: 8px;
    font-size: 12px;
    color: var(--text-soft);
  }
  .legend span {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .sw {
    width: 32px;
    height: 20px;
    border-radius: 6px;
    display: grid;
    place-items: center;
  }
  .sw.block-focus,
  .sw.block-worked {
    background: var(--task-free-bg);
    color: var(--task-free-text);
  }
  .sw.block-missed {
    border: 1.5px dashed var(--text-soft);
  }
  .sync {
    display: flex;
    align-items: center;
    gap: 12px;
    width: 100%;
    min-height: 40px;
    border: 0;
    border-radius: var(--radius);
    background: none;
    padding: 8px;
    font-size: 13px;
    color: var(--text-soft);
  }
  .sync:hover {
    background: var(--bg-hover);
  }
  .link {
    border: 0;
    background: none;
    color: var(--text-soft);
    font-size: 12px;
    padding: 6px 0;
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
    display: flex;
    flex-direction: column;
  }
  .card,
  .panel {
    background: var(--surface);
    border-radius: var(--radius-card);
    overflow: hidden;
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .card {
    flex: 1;
  }
  .panel {
    width: 336px;
    flex: none;
  }
  .panel.wide {
    width: auto;
    flex: 1;
  }
  .panel-head {
    flex: none;
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 14px 8px 6px 14px;
  }
  .panel-head h2 {
    flex: 1;
    margin: 0 8px;
    font-size: 18px;
    font-weight: 600;
  }
  .panel-head .segmented {
    flex: 1;
  }
  .panel-head .on.icon-btn {
    color: var(--accent);
  }
  .panel-foot {
    flex: none;
    display: flex;
    gap: 8px;
    padding: 12px 14px 14px;
    border-top: 1px solid var(--line);
  }
  .panel-foot .btn {
    flex: 1;
    min-height: 44px;
  }
  .tasks {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 4px 10px 12px;
    scrollbar-width: thin;
  }
  /* Alone, the list gets the room: categories in columns. */
  .panel.wide .tasks {
    padding-inline: 24px;
  }
  .panel.wide .tasks :global(.groups:not(.days)) {
    columns: 340px;
    column-gap: 28px;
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
    margin: 12px 12px 0;
    padding: 10px 16px;
    border-radius: 16px;
    background: var(--warn-soft);
    color: var(--warn);
    font-weight: 500;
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
    width: 340px;
    max-width: calc(100vw - 24px);
    background: var(--surface);
    border-radius: var(--radius-card);
    box-shadow: var(--shadow);
    padding: 20px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    user-select: text;
  }
  .pop-title {
    font-size: 20px;
    font-weight: 600;
    letter-spacing: -0.3px;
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
    left: 50%;
    transform: translateX(-50%);
    bottom: 28px;
    z-index: 30;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    max-width: calc(100vw - 24px);
  }
  .toast {
    display: flex;
    touch-action: pan-y pinch-zoom; /* see .fab */
    align-items: center;
    gap: 12px;
    background: var(--text);
    color: var(--bg);
    font-weight: 500;
    border-radius: 16px;
    padding: 14px 20px;
    max-width: 520px;
    box-shadow: var(--shadow);
  }
  .toast button {
    border: 0;
    background: none;
    padding: 0 4px;
    font-weight: 700;
    text-decoration: underline;
    text-underline-offset: 3px;
  }
  .toast.error {
    background: var(--danger);
    color: var(--on-accent);
  }
  .toast.ok {
    background: var(--text);
  }
  .code {
    display: block;
    font: 600 15px/1.6 ui-monospace, "SF Mono", Menlo, monospace;
    overflow-wrap: anywhere;
    background: var(--bg-hover);
    border-radius: 8px;
    padding: 12px 14px;
    user-select: text;
  }
  .popover .close {
    align-self: flex-end;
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
  .ctxlist .meet {
    flex: 1;
    min-height: 44px;
    text-align: left;
    overflow-wrap: anywhere;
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
  .search {
    position: fixed;
    z-index: 30;
    top: 88px;
    left: 50%;
    transform: translateX(-50%);
    width: min(600px, calc(100vw - 24px));
    max-height: min(70vh, 560px);
    display: flex;
    flex-direction: column;
    background: var(--surface);
    border-radius: 28px;
    box-shadow: var(--shadow);
    overflow: hidden;
    padding: 10px;
  }
  .search input {
    min-height: 48px;
    padding: 0 16px;
    border-radius: 20px;
    font-size: 17px;
    flex: none;
  }
  .search h3 {
    margin: 12px 14px 4px;
    color: var(--text-soft);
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

  .side-backdrop {
    position: fixed;
    inset: 0;
    z-index: 14;
    background: var(--scrim);
  }
  /* Phones: what is beside the calendar moves into the bar at the bottom. */
  /* Today's date in the calendar sheet. */
  .todaybtn {
    position: relative;
  }
  .todaybtn span {
    position: absolute;
    top: 63%;
    left: 50%;
    transform: translate(-50%, -50%);
    font-size: 9px;
    font-weight: 700;
    line-height: 1;
  }
  .month-btn {
    display: flex;
    align-items: center;
    gap: 6px;
    max-width: 100%;
    min-height: 44px;
    border: 0;
    background: none;
    padding: 0;
    font-weight: inherit;
    letter-spacing: inherit;
  }
  .month-btn span {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .tabs {
    flex: none;
    display: flex;
    padding: 8px 12px 10px;
    border-top: 1px solid var(--line);
  }
  .tabs button {
    flex: 1;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 4px;
    border: 0;
    background: none;
    padding: 0;
    font-size: 12px;
    font-weight: 600;
  }
  /* At the corner of the icon, wherever one is on the page. */
  .areas > button,
  .tabs span {
    position: relative;
  }
  .areas .badge,
  .tabs .badge {
    position: absolute;
    top: 0;
    left: 50%;
    min-width: 18px;
    margin-left: 5px;
    padding: 0 5px;
    font-size: 11px;
    line-height: 18px;
    text-align: center;
    background: var(--accent);
    color: var(--on-accent);
  }
  .tabs span {
    width: 64px;
    height: 32px;
    border-radius: 16px;
    display: grid;
    place-items: center;
    color: var(--text-soft);
  }
  .tabs .on span {
    background: var(--accent-soft);
    color: var(--on-accent-soft);
  }
  .fab {
    position: fixed;
    /* A finger that lands here still scrolls the calendar below: up and down only. */
    touch-action: pan-y pinch-zoom;
    right: calc(16px + env(safe-area-inset-right));
    bottom: calc(94px + env(safe-area-inset-bottom));
    z-index: 8;
    width: 60px;
    height: 60px;
    border: 0;
    border-radius: 20px;
    background: var(--accent);
    color: var(--on-accent);
    display: grid;
    place-items: center;
    box-shadow: 0 6px 18px rgb(40 30 140 / 35%);
  }
  @media (max-width: 1240px) {
    .brand {
      min-width: 0;
    }
    .brand > span,
    .weeks {
      display: none;
    }
  }
  @media (max-width: 1000px) and (min-width: 761px) {
    .side {
      position: fixed;
      z-index: 15;
      left: 12px;
      top: 64px;
      bottom: 12px;
      width: 290px;
      padding: 18px;
      background: var(--surface);
      border-radius: var(--radius-card);
      box-shadow: var(--shadow);
      /* Hidden also for screen readers and UI automation while closed. */
      visibility: hidden;
      opacity: 0;
      transition: opacity 0.15s;
    }
    .side.open {
      visibility: visible;
      opacity: 1;
    }
    .panel:not(.wide) {
      width: 300px;
    }
  }
  @media (max-width: 760px) {
    .top {
      padding: 8px 8px 2px 16px;
      gap: 4px;
    }
    .brand {
      display: none;
    }
    h1 {
      font-size: 24px;
      letter-spacing: -0.4px;
    }
    .main {
      padding: 0;
    }
    .card {
      border-radius: 28px 28px 0 0;
    }
    .panel,
    .panel.wide {
      width: auto;
      flex: 1;
      background: none;
      border-radius: 0;
    }
    .tasks,
    .panel.wide .tasks {
      padding: 4px 12px 100px;
    }
    .side {
      position: fixed;
      z-index: 15;
      left: 0;
      right: 0;
      bottom: 0;
      width: auto;
      max-height: 88%;
      padding: 22px 20px calc(20px + env(safe-area-inset-bottom));
      background: var(--surface);
      border-radius: 28px 28px 0 0;
      box-shadow: var(--shadow);
      transform: translateY(105%);
      /* Hidden also for screen readers and UI automation while closed. */
      visibility: hidden;
      transition:
        transform 0.2s,
        visibility 0.2s;
    }
    .about button {
      min-height: 44px;
    }
    /* On the line of the version: a line below it would lie outside the sheet. */
    .about .newer {
      margin-left: auto;
    }
    .side.open {
      transform: none;
      visibility: visible;
    }
    /* Dialogs and menus come from below. */
    .hint,
    .popover,
    .createmenu {
      left: 0 !important;
      right: 0;
      top: auto !important;
      bottom: 0;
      width: auto;
      max-width: none;
      max-height: calc(100% - 32px);
      overflow-y: auto;
      transform: none;
      border-radius: 28px 28px 0 0;
      padding: 22px 20px calc(22px + env(safe-area-inset-bottom));
    }
    .popover,
    .accountmenu {
      z-index: 21;
    }
    .search {
      top: calc(12px + env(safe-area-inset-top));
      max-height: 80vh;
    }
    .pop-backdrop {
      z-index: 20;
      background: var(--scrim);
    }
    .toasts {
      bottom: calc(90px + env(safe-area-inset-bottom));
      width: calc(100vw - 24px);
    }
  }
</style>
