// Typed wrappers around the Rust commands (src-tauri/src/main.rs).
import { invoke } from "@tauri-apps/api/core";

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
  /** Signed in, but the provider rejected the login: sign in again. */
  expired: boolean;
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
}

export interface CalendarChoice {
  id: string;
  name: string;
  primary: boolean;
}

export interface CalItem {
  uid: string;
  kind: "event" | "block";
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
  recurring: boolean;
  editable: boolean;
  /** An invitation from someone else: removing it declines it. */
  invited: boolean;
  task_uid: string | null;
  /** Blocks: plan or reality ("running": `end` is now). Empty for events. */
  status: "" | "planned" | "missed" | "running" | "worked";
  /** Checked off: an event occurrence, or worked time. */
  done: boolean;
}

export interface TaskDto {
  uid: string;
  title: string;
  notes: string;
  account: AccountName;
  priority: number;
  duration_min: number;
  min_chunk_min: number;
  max_chunk_min: number;
  due: string | null;
  earliest: string | null;
  done: boolean;
  encrypt: boolean;
  planned_min: number;
  late: boolean;
  next_block: string | null;
  /** Real work so far, in minutes (a running round counted up to now). */
  worked_min: number;
  /** Start of the work going on right now, if any. */
  running_since: string | null;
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
  /** Whole days: start/end are local midnights, end exclusive. */
  all_day: boolean;
  origin?: string;
  /** Read-only details from Google. */
  organizer?: string | null;
  attendees?: Attendee[];
  conference?: string | null;
  link?: string | null;
  editable?: boolean;
  /** An invitation from someone else: removing it declines it instead of deleting it. */
  invited?: boolean;
  /** Opened from one occurrence of a series: its start (start/end are that occurrence's). */
  occurrence?: string | null;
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

export interface ReviewItem {
  key: string;
  change: "added" | "modified" | "deleted" | "invalid";
  item_kind: "event" | "task" | "block";
  title: string;
  fields: { label: string; before: string; after: string }[];
  error: string | null;
  exposes_plaintext: boolean;
  /** Removing a native event: what happens at the provider. */
  native: "decline" | "delete" | null;
  time_before: [string, string] | null;
  time_after: [string, string] | null;
}

export interface SyncResult {
  received: number;
  merged: number;
  removed: number;
  pushed: number;
  deleted_remote: number;
  calendar_written: number;
  calendar_removed: number;
  skipped: string[];
  at_risk: [string, number][];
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
  proposals: number;
}

export const api = {
  status: () => invoke<Status>("status"),
  calendar: (from: Date, to: Date) =>
    invoke<CalItem[]>("calendar", { from: from.toISOString(), to: to.toISOString() }),
  tasks: () => invoke<TaskDto[]>("tasks"),
  saveTask: (task: TaskDto, allowPlaintext: boolean) =>
    invoke<string>("save_task", { task, allowPlaintext }),
  deleteTask: (uid: string) => invoke<void>("delete_task", { uid }),
  review: () => invoke<ReviewItem[]>("review"),
  approve: (keys: string[], allowPlaintext: boolean) =>
    invoke<void>("approve", { keys, allowPlaintext }),
  reject: (keys: string[]) => invoke<void>("reject", { keys }),
  sync: () => invoke<SyncResult>("sync"),
  agentModels: () => invoke<{ models: string[]; current: string }>("agent_models"),
  agentSetModel: (model: string) => invoke<void>("agent_set_model", { model }),
  agentChat: (history: AgentMessage[], text: string) => invoke<AgentTurn>("agent_chat", { history, text }),
  hasEditor: () => invoke<boolean>("has_editor"),
  /** `occurrence`: start of the occurrence clicked in a series. */
  getEvent: (uid: string, occurrence: string | null = null) => invoke<EventDto>("get_event", { uid, occurrence }),
  takePendingRef: () => invoke<string | null>("take_pending_ref"),
  resolveRef: (reference: string) =>
    invoke<{ uid: string; kind: "block" | "event" | "task"; start: string; task_uid: string | null } | null>("resolve_ref", { reference }),
  /** `onlyThis`: of a series opened at one occurrence, change just that one. */
  saveEvent: (event: EventDto, allowPlaintext: boolean, onlyThis = false) =>
    invoke<string>("save_event", { event, allowPlaintext, onlyThis }),
  /** `occurrence`: leave just that occurrence out of its series. */
  deleteEvent: (uid: string, occurrence: string | null = null) => invoke<void>("delete_event", { uid, occurrence }),
  /** `occurrence`: of a series, move just the occurrence starting there. */
  reschedule: (uid: string, start: Date, end: Date, occurrence: string | null = null) =>
    invoke<void>("reschedule", { uid, start: start.toISOString(), end: end.toISOString(), occurrence }),
  startTask: (uid: string) => invoke<void>("start_task", { uid }),
  /** Minutes just worked (0: nothing kept). */
  stopTask: () => invoke<number>("stop_task"),
  /** Minutes really worked on the task in total. */
  finishTask: (uid: string, block: string | null = null) => invoke<number>("finish_task", { uid, block }),
  confirmBlock: (uid: string) => invoke<void>("confirm_block", { uid }),
  setEventDone: (uid: string, start: Date, done: boolean) =>
    invoke<void>("set_event_done", { uid, start: start.toISOString(), done }),
  openInEditor: () => invoke<void>("open_in_editor"),
  openUrl: (url: string) => invoke<void>("open_url", { url }),
  setupCreate: () => invoke<string>("setup_create"),
  setupJoin: (code: string) => invoke<void>("setup_join", { code }),
  recoveryCode: () => invoke<string>("recovery_code"),
  login: (account: AccountName) => invoke<string>("login", { account }),
  logout: (account: AccountName) => invoke<string | null>("logout", { account }),
  calendars: (account: AccountName) => invoke<CalendarChoice[]>("calendars", { account }),
  setCalendar: (account: AccountName, choice: CalendarChoice) => invoke<void>("set_calendar", { account, choice }),
  addAccount: (name: string, provider: Provider) => invoke<string>("add_account", { name, provider }),
  renameAccount: (account: AccountName, name: string) => invoke<void>("rename_account", { account, name }),
  setAccountProvider: (account: AccountName, provider: Provider) =>
    invoke<void>("set_account_provider", { account, provider }),
  removeAccount: (account: AccountName) => invoke<string | null>("remove_account", { account }),
};

/** A new event. Whole-day entries start free: they rarely block the day. */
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
    min_chunk_min: 30,
    max_chunk_min: 120,
    due: null,
    earliest: null,
    done: false,
    encrypt: true,
    planned_min: 0,
    late: false,
    next_block: null,
    worked_min: 0,
    running_since: null,
  };
}
