// Typed wrappers around the Rust commands (src-tauri/src/main.rs).
import { invoke } from "@tauri-apps/api/core";
import { change } from "./changes.svelte";

/** A calendar id (`private`, `work`, …; see `kaboome-core/src/accounts.rs`). */
export type AccountName = string;
export type Provider = "google" | "outlook";

export interface AccountInfo {
  account: AccountName;
  name: string;
  provider: Provider;
  /** The mandatory private calendar (holds Kaboome's data, cannot be removed). */
  private: boolean;
  email: string | null;
  calendar: string | null;
  needs_calendar: boolean;
  /** This device reaches the calendar and knows which one it is. */
  bound: boolean;
  /** Signed in, but the provider rejected the login: sign in again. */
  expired: boolean;
  /** A group: a calendar shared with others; its tasks are synced through it. */
  group: boolean;
  /** People from this account's address book are suggested when inviting (opt-in). */
  contacts: boolean;
  /** When guests are free is looked up for meetings that schedule themselves. */
  free_busy?: boolean;
}

export interface Status {
  dir: string;
  open: boolean;
  /** A folder exists but could not be opened. */
  exists: boolean;
  error: string | null;
  backend: string;
  accounts: AccountInfo[];
  pending: number;
  /** Whether sign-in has an OAuth client file, per provider. */
  clients: Record<Provider, boolean>;
  /** Whether syncing can run: the private calendar is signed in (or the mock is used). */
  ready: boolean;
}

/** Other AI programs (MCP clients), see `mcp.rs`. */
export interface McpInfo {
  allowed: boolean;
  /** Terminal command for Claude Code. */
  claude: string;
  /** Configuration for Claude Desktop and others (JSON). */
  config: string;
  /** Kaboome runs from a temporary place: neither would keep working. */
  temporary: boolean;
}

export interface CalendarChoice {
  id: string;
  name: string;
  primary: boolean;
}

export interface CalItem {
  uid: string;
  kind: "event" | "block" | "state";
  title: string;
  location: string;
  start: string;
  end: string;
  all_day: boolean;
  busy: boolean;
  account: AccountName;
  origin: "google" | "local";
  encrypted: boolean;
  pinned: boolean;
  /** An own event whose time is to stay: the assistant does not move it. */
  fixed: boolean;
  recurring: boolean;
  editable: boolean;
  /** An invitation from someone else: removing it declines it. */
  invited: boolean;
  /** Worked time: the task worked on. `null` for focus time (for no task in particular). */
  task_uid: string | null;
  /** Blocks: plan or reality ("running": `end` is now). Empty for events. */
  status: "" | "planned" | "missed" | "running" | "worked";
  /** Checked off: an event occurrence, or worked time. */
  done: boolean;
  /** Blocks: the task's checklist progress and the first open line. */
  lines_done: number;
  lines_total: number;
  next_line: string | null;
  /** Focus time: the day it counts to (after midnight possibly the one before). Null otherwise. */
  day: string | null;
}

/** One line of a task's checklist (`- [ ]`, `- [0/8]`, `- [0/6h]` in the notes). */
export interface ChecklistLine {
  key: string;
  label: string;
  indent: number;
  kind: "check" | "count" | "time";
  done: boolean;
  count: number;
  target: number;
  worked_min: number;
  remaining_min: number;
  estimate_min: number;
  /** The `⏰` reminders, in words. */
  reminders: string[];
}

export interface Checklist {
  lines: ChecklistLine[];
  /** What is wrong with the notes, if anything. */
  error: string | null;
  /** What is left on the open time lines, in minutes. */
  remaining_min: number;
}

export interface TaskDto {
  uid: string;
  title: string;
  notes: string;
  account: AccountName;
  priority: number;
  duration_min: number;
  due: string | null;
  earliest: string | null;
  done: boolean;
  encrypt: boolean;
  /** Category in the task list ("" = none). */
  category: string;
  /** The day the user committed it to (`YYYY-MM-DD`), set with `commitTask`. */
  day: string | null;
  /** The focus block of that day it is meant for, if one was chosen. */
  block: string | null;
  /** A group's task (listed under the group). */
  group: boolean;
  /** Someone else in the group took it on. */
  taken_by_other: boolean;
  /** What the list warns about. */
  notice: "noDay" | "dayAfterDue" | "overdue" | null;
  /** Real work so far, in minutes (a running round counted up to now). */
  worked_min: number;
  /** Start of the work going on right now, if any. */
  running_since: string | null;
  /** RRULE of a recurring task; `earliest`–`due` is the first window. */
  repeat: string | null;
  /** Recurring tasks: on how many days of a week it is enough (null: every time). */
  goal_days?: number | null;
  /** What start, finish and check marks act on (the current occurrence of a recurring task). */
  work_uid: string;
  /** Occurrences of a routine only: their window (on the day they fall on), and
   *  whether that day was chosen by moving it there. */
  window?: [string, string] | null;
  moved?: boolean;
  /** Habits with a goal per week: how the week of this occurrence stands. */
  goal?: { done: number; target: number; this_week: boolean } | null;
  checklist: Checklist;
}

export interface EventDto {
  uid: string;
  title: string;
  location: string;
  notes: string;
  account: AccountName;
  start: string;
  end: string;
  /** RRULE text, e.g. "FREQ=WEEKLY;BYDAY=TU"; empty for a single event. */
  repeat: string;
  busy: boolean;
  encrypt: boolean;
  /** The assistant does not move it (own events). */
  fixed: boolean;
  /** Whole days: start/end are local midnights, end exclusive. */
  all_day: boolean;
  origin?: string;
  /** Read-only details from Google. */
  organizer?: string | null;
  attendees?: Attendee[];
  meeting?: { id: string | null; phones: string[] };
  conference?: string | null;
  link?: string | null;
  editable?: boolean;
  /** An invitation from someone else: removing it declines it instead of deleting it. */
  invited?: boolean;
  /** Opened from one occurrence of a series: its start (start/end are that occurrence's). */
  occurrence?: string | null;
  /** The checklist in the notes, for this occurrence (read-only field). */
  checklist?: Checklist;
  /** Kaboome's own events: further calendars it also shows in. Calendars not
   *  listed show it as busy anyway. */
  also?: AlsoDto[];
  /** Of those with details: not confirmed for the calendar this device uses, so it
   *  shows "Blocked" (read-only field). */
  unconfirmed?: AccountName[];
  /** How guests are invited (own events): nobody notified, a native invitation
   *  with title (and details), or a neutral one titled "Kaboome". */
  invite?: InviteMode;
  /** A group event someone else hosts: read-only, answered instead. */
  host_other?: boolean;
  /** A group event for its host and guests only (read-only field). */
  hosted?: boolean;
  /** Without guests: show such an event to the whole group. */
  whole_group?: boolean;
  /** This person's answer to such an event. */
  my_answer?: string | null;
}

/** An event whose details some calendars are to show, but do not until confirmed. */
export interface Unconfirmed {
  uid: string;
  title: string;
  start: string;
  all_day: boolean;
  accounts: AccountName[];
}

export type InviteMode = "private" | "open" | "open-details" | "neutral";

/** One further calendar of an event: busy only, or with details (a plaintext copy there). */
export interface AlsoDto {
  account: AccountName;
  details: boolean;
}

/** A guest suggestion (see kaboome-core `people`). */
export interface Person {
  /** Lower case, without mailto:. */
  email: string;
  name: string;
  source: "calendar" | "group" | "contacts" | "connected" | "typed";
  /** Shares a group with the user: an encrypted invitation is possible. */
  kaboome: boolean;
  /** The user's groups (account ids) this person is a member of. */
  groups?: string[];
}

export interface Attendee {
  /** mailto:… */
  address: string;
  name: string;
  /** ACCEPTED | DECLINED | TENTATIVE | NEEDS-ACTION | "" */
  status: string;
  resource: boolean;
  optional: boolean;
}

/** A change as it was shown: a decision counts only for exactly that. */
export interface Shown {
  key: string;
  stamp: string;
}

/** A change the assistant proposed. */
export interface Proposal extends Shown {
  /** Stamp of a change that already waited on the same item and is now part of this one. */
  waited?: string;
}

export interface ReviewItem extends Shown {
  change: "added" | "modified" | "deleted" | "invalid";
  item_kind: "event" | "task" | "block" | "state";
  title: string;
  fields: { label: string; before: string; after: string }[];
  error: string | null;
  exposes_plaintext: boolean;
  /** Moves an event whose time the user fixed. */
  moves_fixed: boolean;
  /** Deleted elsewhere while this change waited: approving brings it back ("returns"), but
   *  not an event that belongs to Google or Outlook ("stays" deleted there). */
  gone: "returns" | "stays" | null;
  /** Removing a native event: what happens at the provider. */
  native: "decline" | "delete" | null;
  /** A guest of a group event suggests this change: address (name). */
  suggested_by: string | null;
  time_before: [string, string] | null;
  time_after: [string, string] | null;
}

/** A calendar shared with the user (colleague, family …), read through one of their
 * accounts and copied to data/context/calendars/<id>.ics for the assistant. */
export interface ContextCalendar {
  id: string;
  name: string;
  account: AccountName;
  calendar: string;
  fetched: string | null;
  error: string | null;
}

/** What an action returns, and the number it can be undone with for a few seconds
 *  (`null`: nothing changed, or something new was created). Until then nothing about it is sent. */
export interface Done<T> {
  value: T;
  undo: number | null;
}

export interface SyncResult {
  /** No connection: nothing happened; the app tries again by itself. */
  offline: boolean;
  /** The changes in the review come first; only what the user hid was sent. */
  review_first: boolean;
  received: number;
  merged: number;
  removed: number;
  pushed: number;
  deleted_remote: number;
  calendar_written: number;
  calendar_removed: number;
  skipped: string[];
  /** Something waits because it can still be undone: sync again soon. */
  held: boolean;
  /** Days whose committed tasks do not fit: day (`YYYY-MM-DD`), calendar, minutes missing. */
  at_risk: [string, string, number][];
}

/** A state (sick, away …) with its rules (`pause=<uid>`, `nofocus`, `focusmax=PT2H`, `effort=<uid>/PT30M`). */
/** A meeting that schedules itself: the rule, and the weeks from this one on. */
export interface Meeting {
  /** Empty for a new one. */
  uid: string;
  title: string;
  guests: { address: string; name: string; optional: boolean }[];
  account: AccountName;
  minutes: number;
  /** Every 1, 2 or 4 weeks. */
  every: number;
  /** YYYY-MM-DD, a day of the first week. */
  first: string;
  /** 0 is Monday. */
  best_day: number;
  best_at: string;
  /** HH:MM; `to` up to 24:00. */
  allowed: { day: number; from: string; to: string }[];
  priority: number;
  timezone: string;
  paused: boolean;
  /** Read-only: the user agreed to what provider and guests see. */
  confirmed?: boolean;
  /** Read-only: this device uses the calendar that was confirmed, so it sends. */
  sends?: boolean;
  weeks?: MeetingWeek[];
}

export interface MeetingWeek {
  /** UID of the event. */
  event: string;
  monday: string;
  start: string | null;
  skipped: "no_slot" | "too_often" | "removed" | "asked" | null;
  /** Skipped, and the user has not said "got it" yet. */
  news: boolean;
  /** Too late to move it: the user decides. */
  question: "declined" | "conflict" | null;
}

export interface StateDto {
  uid: string;
  title: string;
  notes: string;
  start: string;
  end: string | null;
  /** RRULE: repeats like an event; `end` then ends the first time. */
  repeat?: string | null;
  rules: string[];
  /** Read-only: the rules in words, and whether it holds now. */
  rules_text?: string[];
  active?: boolean;
}

export interface Alert {
  task_uid: string;
  task: string;
  key: string;
  text: string;
  at: string;
}

/** What keeps alerting until acted on. */
export interface Alarms {
  reminders: Alert[];
  /** Start and end; no end if nothing is planned ahead. */
  free_window: [string, string | null] | null;
  /** The day whose tasks it is for. */
  free_day: string | null;
  /** The running task, past its estimate and not done yet. */
  overrun: { task_uid: string; task: string; estimate_min: number; since: string } | null;
}

export interface AgentMessage {
  role: "system" | "user" | "assistant" | "tool";
  content: string;
  tool_calls?: { function: { name: string; arguments: unknown } }[];
  tool_name?: string;
}

export interface AgentStep {
  tool: string;
  args: Record<string, unknown>;
  ok: boolean;
  summary: string;
}

export interface AgentTurn {
  messages: AgentMessage[];
  steps: AgentStep[];
  /** The changes proposed in this turn. */
  proposals: Proposal[];
  /** The chat it was saved in (data/chats/<id>.json). */
  chat_id: string;
}

export interface EventHit {
  uid: string;
  title: string;
  location: string;
  start: string;
  end: string;
  all_day: boolean;
  account: string;
  kind: "event" | "state";
  recurring: boolean;
}

export interface ChatSummary {
  id: string;
  title: string;
  started: string;
  updated: string;
  snippet: string;
}

export interface Chat {
  id: string;
  title: string;
  started: string;
  updated: string;
  messages: AgentMessage[];
  /** What an answer proposed: index of the message → the changes. */
  proposals?: Record<string, Proposal[]>;
}

/** The hours focus time is kept to; days: 0 is Monday, times `HH:MM` up to `24:00`. */
export interface FocusHours {
  days: number[];
  from: string;
  to: string;
}

/** How focus time is planned, in minutes (steps of 15). */
export interface Planner {
  focus_break_mins: number;
  focus_min_mins: number;
  focus_max_mins: number;
  free_window_mins: number;
}

export type MailSource = "imap" | "gmail" | "outlook";

/** A meeting link from a mail that names no time. */
export interface MailDraft {
  title: string;
  link: string;
  details: string;
  sender?: string;
}

/** A folder is always scoped to one mailbox. */
export type MailFolder = "inbox" | "sent" | "archive" | "trash";
export type MailHeader = { source: MailSource; id: string; title: string; sender: string; at: number; unread: boolean };
export type Letter = { id: string; text: string; reply: string; message_id: string; meeting: string | null; calendar: boolean; truncated: boolean };
export type MailAction = "read" | "unread" | "archive" | "trash";
export type MailReminder = { key: string; header: MailHeader; folder: MailFolder; at: string };
export type MailPage = { rows: MailHeader[]; next: string | null };

export interface MailStatus {
  full?: boolean;
  source: MailSource;
  drafts: MailDraft[];
}

/** Whether the local Ollama answers, is installed but stopped, or is missing. */
export type OllamaState = "running" | "stopped" | "missing";
/** Who answers in the assistant on this device. */
export type AgentBackend = "ollama" | "device" | "claude";
/** The model on the phone: not there, on its way, being checked, ready. */
export interface DeviceModelStatus {
  supported: boolean;
  stage: "absent" | "downloading" | "waiting" | "verifying" | "ready" | "failed";
  /** Bytes loaded or checked so far, and in total. */
  done: number;
  bytes: number;
}
export type ClaudeStatus = "signed-in" | "signed-out" | "outdated" | "unknown" | "missing";
/** The Claude Code in use; `version` is null when it does not say. */
export interface ClaudeCli {
  path: string;
  version: string | null;
  required: string;
  /** The user entered the path. */
  chosen: boolean;
}
/** The error of a turn when Claude needs a (new) sign-in. */
export const CLAUDE_SIGNED_OUT = "claude-signed-out";

export interface AgentModels {
  backend: AgentBackend;
  /** Nothing the assistant sees leaves this device. */
  local: boolean;
  /** Empty if the one stored is a cloud model of Ollama. */
  current: string;
  /** The local models that are there. */
  models: string[];
  /** The local model used last, also when nothing answers for it now. */
  local_model: string;
  /** Empty where Claude cannot be chosen (phones). */
  claude_models: string[];
  /** Ollama has cloud models; they are not offered. */
  cloud_hidden: boolean;
  ollama: OllamaState | null;
  /** Only while Claude is chosen. */
  claude: ClaudeStatus | null;
  claude_cli: ClaudeCli | null;
}

/** A newer version of Kaboome, with its release notes (Markdown, shown as text only). */
export interface Release {
  version: string;
  notes: string;
  size: number;
}

/** `commit`: of an automatic build, which has the version of the release before it; else empty. */
export interface AppVersion {
  version: string;
  commit: string;
}

export interface UpdateStatus {
  /** Android installs updates itself, iOS opens the release's page, the desktop shows the notes first. */
  way: "install" | "page" | "notes";
  /** Whether it looks for updates by itself. */
  enabled: boolean;
  current: string;
  checked: string | null;
  /** For the hint beside the version: a newer version that was not skipped. */
  newer: Release | null;
  /** For the banner: the same, but not for a day after "Later". */
  offer: Release | null;
  /** An installation waits for the permission to install apps. */
  waiting: boolean;
}

const asShown = (items: Shown[]): Shown[] => items.map(({ key, stamp }) => ({ key, stamp }));

export const api = {
  status: () => invoke<Status>("status"),
  calendar: (from: Date, to: Date) =>
    invoke<CalItem[]>("calendar", { from: from.toISOString(), to: to.toISOString() }),
  tasks: () => invoke<TaskDto[]>("tasks"),
  saveTask: (task: TaskDto, allowPlaintext: boolean) =>
    change(() => invoke<Done<string>>("save_task", { task, allowPlaintext })),
  deleteTask: (uid: string) => change(() => invoke<Done<void>>("delete_task", { uid })),
  /** Takes an action back (see `Done`). */
  undo: (id: number) => change(() => invoke<void>("undo", { id })),
  /** Send now: ends every offer to undo. */
  undoEnd: () => invoke<void>("undo_end"),
  /** Android: whether the widget lists the latest mails (sender, subject, time); without `enabled` it only asks. */
  mailArchivePreview: (token: string) => invoke<{title:string; sender:string; source:MailSource}>("mail_archive_preview", {token}),
  mailArchiveConfirm: (token: string) => invoke<void>("mail_archive_confirm", {token}),
  recentMail: (enabled?: boolean) => invoke<boolean>("recent_mail", { enabled }),
  mailAvailability: () => invoke<import("./mail/free").Availability | null>("focus_hours"),
  mailSmtpReady: () => invoke<boolean>("mail_smtp_ready"),
  mailSmtp: (config: {host: string; port: number; user: string; password: string; from: string; starttls: boolean}) => invoke<void>("mail_smtp", {config}),
  mailSend: (source: MailSource, draft: {to: string; subject: string; text: string; reply: [MailFolder,string] | null}) => invoke<void>("mail_send", {source, draft}),
  mailAction: (source: MailSource, folder: MailFolder, id: string, action: MailAction) => invoke<void>("mail_action", {source, folder, id, action}),
  mailLater: (source: MailSource, folder: MailFolder, id: string, at: string) => invoke<void>("mail_later", {source, folder, id, at}),
  mailReminders: () => invoke<MailReminder[]>("mail_reminders"),
  mailEnable: (source: MailSource) => invoke<void>("mail_enable", { source }),
  mailList: (source: MailSource, folder: MailFolder, refresh = false, more = false) =>
    invoke<MailPage>("mail_list", { source, folder, refresh, more }),
  mailRead: (source: MailSource, folder: MailFolder, id: string) => invoke<Letter>("mail_read", { source, folder, id }),
  mailPropose: (source: MailSource, folder: MailFolder, id: string) =>
    invoke<{ staged: number; links: MailDraft[] }>("mail_propose", { source, folder, id }),
  mailStatus: () => invoke<MailStatus[]>("mail_status"),
  /** Signs in to a mailbox with a grant of its own (reading only). */
  mailAuthorize: (source: MailSource) => invoke<void>("mail_authorize", { source }),
  imapConnect: (host: string, port: number, user: string, password: string) => invoke<void>("imap_connect", { host, port, user, password }),
  /** Dismisses one link, or without `link` disconnects the mailbox. */
  mailRemove: (source: MailSource, link: string | null) => invoke<void>("mail_remove", { source, link }),
  /** An ICS or EML file; what it holds waits in the review. */
  importInvitation: (raw: number[]) => invoke<{ staged: number; links: MailDraft[] }>("import_invitation", { raw }),
  /** Puts a link with a time into the review; false if it is there already. */
  scheduleInvitation: (draft: MailDraft, start: string, end: string) => invoke<boolean>("schedule_invitation", { draft, start, end }),
  review: () => invoke<ReviewItem[]>("review"),
  approve: (items: Shown[], allowPlaintext: boolean) => change(() => invoke<void>("approve", { shown: asShown(items), allowPlaintext })),
  reject: (items: Shown[]) => change(() => invoke<void>("reject", { shown: asShown(items) })),
  sync: () => invoke<SyncResult>("sync"),
  /** Whether this device rings for reminders (else only the banner). */
  deviceAlerts: () => invoke<boolean>("device_alerts"),
  setDeviceAlerts: (ring: boolean) => invoke<void>("set_device_alerts", { ring }),
  contextCalendars: () => invoke<ContextCalendar[]>("context_calendars"),
  contextChoices: (account: AccountName) => invoke<CalendarChoice[]>("context_choices", { account }),
  addContextCalendar: (account: AccountName, calendar: string, name: string) =>
    invoke<void>("add_context_calendar", { account, calendar, name }),
  removeContextCalendar: (id: string) => invoke<void>("remove_context_calendar", { id }),
  /** The app came to the front: sync now if one is due. */
  syncIfDue: () => invoke<void>("sync_if_due"),
  agentModels: () => invoke<AgentModels>("agent_models"),
  agentBackend: () => invoke<AgentBackend>("agent_backend"),
  /** Who answers from now on. `consent`: the user has just confirmed what goes to Anthropic. */
  agentChoose: (backend: AgentBackend, model: string, consent: boolean) => invoke<void>("agent_choose", { backend, model, consent }),
  deviceModel: () => invoke<DeviceModelStatus>("device_model"),
  /** `metered`: also over mobile data. */
  deviceModelDownload: (metered: boolean) => invoke<void>("device_model_download", { metered }),
  /** Stops the download, or deletes the model. */
  deviceModelRemove: () => invoke<void>("device_model_remove"),
  /** Ends the answer under way. */
  deviceModelStop: () => invoke<void>("device_model_stop"),
  /** Where Claude Code is; empty: look for it. */
  claudeSetPath: (path: string) => invoke<void>("claude_set_path", { path }),
  /** Starts the sign-in and returns its address. */
  claudeLogin: () => invoke<string>("claude_login"),
  claudeLoginCode: (code: string) => invoke<void>("claude_login_code", { code }),
  /** False while it waits; an error when it did not work. */
  claudeLoginDone: () => invoke<boolean>("claude_login_done"),
  claudeLoginCancel: () => invoke<void>("claude_login_cancel"),
  /** Starts the installed Ollama and waits until it answers. */
  agentStartOllama: () => invoke<OllamaState>("agent_start_ollama"),
  agentChat: (history: AgentMessage[], text: string, chatId: string | null) =>
    invoke<AgentTurn>("agent_chat", { history, text, chatId }),
  searchEvents: (query: string) => invoke<EventHit[]>("search_events", { query }),
  chats: (query: string) => invoke<ChatSummary[]>("chats", { query }),
  openChat: (id: string) => invoke<Chat>("open_chat", { id }),
  deleteChat: (id: string) => invoke<void>("delete_chat", { id }),
  hasEditor: () => invoke<boolean>("has_editor"),
  /** `occurrence`: start of the occurrence clicked in a series. */
  getEvent: (uid: string, occurrence: string | null = null) => invoke<EventDto>("get_event", { uid, occurrence }),
  takePendingRef: () => invoke<string | null>("take_pending_ref"),
  /** Handed over by another app: shared text, or an event to add to the calendar. */
  takePendingShare: () => invoke<Shared | null>("take_pending_share"),
  resolveRef: (reference: string) =>
    invoke<{ uid: string; kind: "block" | "event" | "task"; start: string; task_uid: string | null } | null>("resolve_ref", { reference }),
  unconfirmedDetails: () => invoke<Unconfirmed[]>("unconfirmed_details"),
  /** `show`: with details from now on; otherwise they stay at "Blocked". */
  answerUnconfirmed: (events: Unconfirmed[], show: boolean) =>
    change(() => invoke<void>("answer_unconfirmed", { events: events.map(({ uid, accounts }) => ({ uid, accounts })), show })),
  /** `onlyThis`: of a series opened at one occurrence, change just that one. */
  saveEvent: (event: EventDto, allowPlaintext: boolean, onlyThis = false) =>
    change(() => invoke<Done<string>>("save_event", { event, allowPlaintext, onlyThis })),
  /** `occurrence`: leave just that occurrence out of its series. */
  deleteEvent: (uid: string, occurrence: string | null = null) => change(() => invoke<Done<void>>("delete_event", { uid, occurrence })),
  /** `occurrence`: of a series, move just the occurrence starting there. */
  reschedule: (uid: string, start: Date, end: Date, occurrence: string | null = null) =>
    change(() => invoke<Done<void>>("reschedule", { uid, start: start.toISOString(), end: end.toISOString(), occurrence })),
  /** Focus time by hand: pinned, for no task in particular. */
  addFocus: (account: AccountName, start: Date, end: Date) =>
    change(() => invoke<Done<string>>("add_focus", { account, start: start.toISOString(), end: end.toISOString() })),
  removeFocus: (uid: string) => change(() => invoke<Done<void>>("remove_focus", { uid })),
  startTask: (uid: string) => change(() => invoke<void>("start_task", { uid })),
  /** Minutes just worked (0: nothing kept). */
  stopTask: () => change(() => invoke<number>("stop_task")),
  /** Minutes really worked on the task in total. */
  finishTask: (uid: string, block: string | null = null) => change(() => invoke<Done<number>>("finish_task", { uid, block })),
  /** Passed focus time: "I worked on this task then". */
  confirmBlock: (uid: string, taskUid: string, done: boolean) =>
    change(() => invoke<Done<void>>("confirm_block", { uid, taskUid, done })),
  /** `day`: `YYYY-MM-DD`, or null to take it back to the list. */
  commitTask: (uid: string, day: string | null, block: string | null = null) =>
    change(() => invoke<Done<void>>("commit_task", { uid, day, block })),
  splitTask: (uid: string, steps: [string, number][]) => change(() => invoke<Done<string[]>>("split_task", { uid, steps })),
  logWork: (uid: string, start: Date, end: Date, done: boolean) =>
    change(() => invoke<Done<void>>("log_work", { uid, start: start.toISOString(), end: end.toISOString(), done })),
  meetings: () => invoke<Meeting[]>("meetings"),
  /** `shown`: the rule as it was opened; only what differs is changed. `confirm` as answer: nothing is saved
   *  yet, the user has to agree to that `item` first (then again with it, its `shown` and `confirm`). */
  saveMeeting: (item: Meeting, shown: Meeting | null, confirm: boolean) =>
    change(() => invoke<{ confirm: { item: Meeting; shown: Meeting | null } } | { saved: string }>("save_meeting", { item, shown, confirm })),
  endMeeting: (uid: string) => change(() => invoke<void>("end_meeting", { uid })),
  answerMeeting: (event: string, reply: "told" | "stay" | "skip") => change(() => invoke<void>("answer_meeting", { event, reply })),
  enableFreeBusy: (account: AccountName) => invoke<boolean>("enable_free_busy", { account }),
  disableFreeBusy: (account: AccountName) => invoke<void>("disable_free_busy", { account }),
  states: () => invoke<StateDto[]>("states"),
  saveState: (item: StateDto) => change(() => invoke<Done<string>>("save_state", { item })),
  deleteState: (uid: string) => change(() => invoke<Done<void>>("delete_state", { uid })),
  /** Null: any free time will do (the default). */
  focusHours: () => invoke<FocusHours | null>("focus_hours"),
  setFocusHours: (hours: FocusHours | null) => change(() => invoke<void>("set_focus_hours", { hours })),
  planner: () => invoke<Planner>("planner_settings"),
  /** `shown`: what the page showed; only what differs from it is changed. */
  setPlanner: (shown: Planner, planner: Planner) => change(() => invoke<void>("set_planner_settings", { shown, planner })),
  alarms: () => invoke<Alarms>("alarms"),
  ackReminder: (uid: string, key: string) => change(() => invoke<void>("ack_reminder", { uid, key })),
  extendOverrun: (uid: string, minutes: number) => change(() => invoke<void>("extend_overrun", { uid, minutes })),
  muteOverrun: () => change(() => invoke<void>("mute_overrun")),
  dismissFreeWindow: () => change(() => invoke<void>("dismiss_free_window")),
  makeGroup: (account: AccountName) => invoke<void>("make_group", { account }),
  groupInvite: (account: AccountName) => invoke<{ code: string; check: string }>("group_invite", { account }),
  groupJoin: (account: AccountName, code: string) => invoke<{ check: string; left: string | null }>("group_join", { account, code }),
  rotateGroupKey: (account: AccountName) => invoke<void>("rotate_group_key", { account }),
  rotateOwnKey: () => invoke<string>("rotate_own_key"),
  rekey: (code: string) => invoke<void>("rekey", { code }),
  checkEventLine: (uid: string, start: string, key: string, delta: number) =>
    change(() => invoke<void>("check_event_line", { uid, start, key, delta })),
  setEventLineRemaining: (uid: string, start: string, key: string, minutes: number) =>
    change(() => invoke<void>("set_event_line_remaining", { uid, start, key, minutes })),
  setTaskDone: (uid: string, done: boolean) => change(() => invoke<void>("set_task_done", { uid, done })),
  checkLine: (uid: string, key: string, delta: number) => change(() => invoke<void>("check_line", { uid, key, delta })),
  setLineRemaining: (uid: string, key: string, minutes: number) =>
    change(() => invoke<void>("set_line_remaining", { uid, key, minutes })),
  setRemaining: (uid: string, minutes: number) => change(() => invoke<void>("set_remaining", { uid, minutes })),
  setEventDone: (uid: string, start: Date, done: boolean) =>
    change(() => invoke<Done<void>>("set_event_done", { uid, start: start.toISOString(), done })),
  openInEditor: () => invoke<void>("open_in_editor"),
  /** The installed version; asks nobody. */
  appVersion: () => invoke<AppVersion>("app_version"),
  updateStatus: () => invoke<UpdateStatus>("update_status"),
  updateEnable: (on: boolean) => invoke<UpdateStatus>("update_enable", { on }),
  /** Asks GitHub now; also shows a version that was skipped. */
  updateCheck: () => invoke<UpdateStatus>("update_check"),
  updateDismiss: (version: string, skip: boolean) => invoke<UpdateStatus>("update_dismiss", { version, skip }),
  /** Brings the banner back after "Later". */
  updateShow: () => invoke<UpdateStatus>("update_show"),
  /** Downloads, checks and installs. "permission": Android does not allow Kaboome to install apps yet;
   *  "blocked": a protection such as Play Protect stopped it, or Android gave no answer. */
  updateInstall: (version: string) => invoke<"permission" | "cancelled" | "blocked" | "done">("update_install", { version }),
  updateAllowed: () => invoke<boolean>("update_allowed"),
  /** Android's settings page "Install unknown apps"; the installation then waits for the permission. */
  updateSettings: () => invoke<void>("update_settings"),
  updateCancel: () => invoke<void>("update_cancel"),
  openUrl: (url: string) => invoke<void>("open_url", { url }),
  importClient: (provider: Provider, json: string) => invoke<void>("import_client", { provider, json }),
  qrSvg: (text: string) => invoke<string>("qr_svg", { text }),
  setupCreate: () => invoke<string>("setup_create"),
  setupJoin: (code: string) => invoke<void>("setup_join", { code }),
  mcpInfo: (proposals: boolean) => invoke<McpInfo>("mcp_info", { proposals }),
  mcpAllow: (allow: boolean, consent = false) => invoke<void>("mcp_allow", { allow, consent }),
  /** The QR code of "Add device": the recovery code and this device's Google client. */
  deviceQr: () => invoke<string>("device_qr"),
  recoveryCode: () => invoke<string>("recovery_code"),
  login: (account: AccountName) => invoke<string>("login", { account }),
  /** Suggest people from this account's address book: signs in again asking for that
   *  permission too. Resolves to whether the provider granted it. */
  enableContacts: (account: AccountName) => invoke<boolean>("enable_contacts", { account }),
  disableContacts: (account: AccountName) => invoke<void>("disable_contacts", { account }),
  /** Guest suggestions for a name or address, best first. */
  people: (query: string) => invoke<Person[]>("people", { query }),
  /** Answers a group event someone else hosts; sent encrypted with the next sync. */
  answerEvent: (uid: string, status: "ACCEPTED" | "TENTATIVE" | "DECLINED") =>
    change(() => invoke<void>("answer_event", { uid, status })),
  logout: (account: AccountName) => invoke<string | null>("logout", { account }),
  calendars: (account: AccountName) => invoke<CalendarChoice[]>("calendars", { account }),
  /** Says why entries are left in the calendar used before, if so. */
  setCalendar: (account: AccountName, choice: CalendarChoice) => invoke<string | null>("set_calendar", { account, choice }),
  addAccount: (name: string, provider: Provider) => invoke<string>("add_account", { name, provider }),
  renameAccount: (account: AccountName, name: string) => invoke<void>("rename_account", { account, name }),
  setAccountProvider: (account: AccountName, provider: Provider) =>
    invoke<void>("set_account_provider", { account, provider }),
  removeAccount: (account: AccountName) => invoke<{ warning: string | null; notice: string | null }>("remove_account", { account }),
};

/** A new event. Whole-day entries start free: they rarely block the day. */
/** Handed over by another app (Android share sheet, "save in calendar"). */
export interface Shared {
  kind: "task" | "event" | "mail";
  title: string;
  notes: string;
  location: string;
  /** Milliseconds since the epoch; for whole days: midnight UTC. */
  start: number | null;
  end: number | null;
  all_day: boolean;
}

export function emptyEvent(start: Date, allDay = false): EventDto {
  const s = new Date(start);
  if (allDay) s.setHours(0, 0, 0, 0);
  const e = allDay ? new Date(s.getFullYear(), s.getMonth(), s.getDate() + 1) : new Date(s.getTime() + 3_600_000);
  return {
    uid: "",
    title: "",
    location: "",
    notes: "",
    account: "private",
    start: s.toISOString(),
    end: e.toISOString(),
    repeat: "",
    busy: !allDay,
    encrypt: true,
    fixed: false,
    all_day: allDay,
  };
}

export function emptyTask(): TaskDto {
  return {
    uid: "",
    title: "",
    notes: "",
    account: "private",
    priority: 5,
    duration_min: 60,
    due: null,
    earliest: null,
    done: false,
    encrypt: true,
    category: "",
    day: null,
    block: null,
    group: false,
    taken_by_other: false,
    notice: null,
    worked_min: 0,
    running_since: null,
    repeat: null,
    work_uid: "",
    checklist: { lines: [], error: null, remaining_min: 0 },
  };
}

/** The task a block (or a deep link) belongs to: a task, or the series of an occurrence. */
export function taskOf(tasks: TaskDto[], uid: string | null): TaskDto | undefined {
  if (!uid) return undefined;
  return tasks.find((t) => t.uid === uid || t.work_uid === uid || uid.startsWith(t.uid + "~"));
}

/** `YYYY-MM-DD` of a local day. */
export function dayKey(d: Date): string {
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}

/** The local day of `YYYY-MM-DD`. */
export function parseDay(s: string): Date {
  const [y, m, d] = s.split("-").map(Number);
  return new Date(y, m - 1, d);
}
