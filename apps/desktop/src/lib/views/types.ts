// The contract between the app and a calendar view. A view only renders and
// reports what the user did; loading, saving and navigation stay in the app.
// New layouts (e.g. a planner page per week) implement `ViewProps` and get an
// entry in `views/index.ts`.
import type { CalItem, TaskDto } from "../api";

export interface ViewProps {
  /** First day shown. */
  start: Date;
  /** Days the view shows at once (it may show fewer if the screen is too narrow). */
  days: number;
  /** Everything in the range the view asked for (`CalendarView.range`). */
  items: CalItem[];
  tasks: TaskDto[];
  /** Days (`YYYY-MM-DD`) whose committed tasks do not fit into the free time. */
  lateDays: Set<string>;
  /** UID to draw attention to (from a deep link). */
  highlight?: string | null;
  /** A new event being entered right now, shown where it would be. */
  draft?: { start: Date; end: Date; title: string } | null;
  onSelect: (item: CalItem, anchor: DOMRect) => void;
  /** New event at `start`; `allDay` for a whole-day entry; `end` when a time
   *  span was marked by dragging. */
  onCreate: (start: Date, allDay: boolean, end?: Date) => void;
  /** The user scrolled or swiped: `day` is now the first one shown. */
  onStart: (day: Date) => void;
  /** Drag and drop: new time for an event or task block. */
  onReschedule: (item: CalItem, start: Date, end: Date) => Promise<void>;
  /** ▶ / ⏸ on a task block: start work on its task now, or pause it. */
  onPlay: (item: CalItem, anchor: DOMRect) => void;
  /** ✓ on an entry: finish the task of a block, confirm a missed block, or
   *  check off (uncheck) the occurrence of an own event starting at `start`. */
  onCheck: (item: CalItem, start: Date, anchor: DOMRect) => void;
  /** A task from the list was dropped on a day (or on a focus block of it):
   *  the user commits to doing it then. */
  onCommit: (taskUid: string, day: Date, block: string | null) => void;
}
