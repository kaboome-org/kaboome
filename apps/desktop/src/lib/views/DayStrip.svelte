<script lang="ts">
  // Columns of days with a time grid, like Google Calendar's day/3-day/week views.
  // Scrolls sideways through days (buffer on both sides), snaps to whole days.
  // Entries can be moved and resized: mouse drag (bottom edge resizes), or on
  // touch a long press first (then a handle appears for resizing).
  import { onMount } from "svelte";
  import type { CalItem } from "../api";
  import { t, tn } from "../i18n/index.svelte";
  import { accountLabel, accountStyle } from "../accounts.svelte";
  import { addDays, fmtDayMonth, fmtRange, fmtTime, fmtWeekday, sameDay, startOfDay } from "../dates";
  import { STRIP_BUFFER } from "./strip";
  import { axisOf, daysSwiped, speedOf, track, type Sample } from "./swipe";
  import type { ViewProps } from "./types";
  import Icon from "../Icon.svelte";
  import { CHECK_LABEL, actions, isFocus, readable } from "./entries";

  let {
    start,
    days: count,
    items,
    tasks,
    lateDays,
    highlight = null,
    draft = null,
    onSelect,
    onCreate,
    onStart,
    onReschedule,
    onPlay,
    onCheck,
    onCommit,
  }: ViewProps = $props();

  /** The drag type of a task from the list. */
  const TASK_DRAG = "text/x-kaboome-task";
  const dayKey = (d: Date) =>
    `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
  /** Tasks committed per day: how many, and their effort in minutes. */
  const committed = $derived.by(() => {
    const m = new Map<string, { n: number; min: number }>();
    for (const t of tasks) {
      if (!t.day || t.done) continue;
      const c = m.get(t.day) ?? { n: 0, min: 0 };
      c.n += 1;
      c.min += Math.max(0, t.duration_min - t.worked_min);
      m.set(t.day, c);
    }
    return m;
  });
  let dropDay = $state<string | null>(null);
  function dragOver(e: DragEvent, day: Date) {
    if (!e.dataTransfer?.types.includes(TASK_DRAG)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "move";
    dropDay = dayKey(day);
  }
  function drop(e: DragEvent, day: Date) {
    const uid = e.dataTransfer?.getData(TASK_DRAG);
    dropDay = null;
    if (!uid) return;
    e.preventDefault();
    e.stopPropagation();
    // Dropped on a focus block: committed to that one.
    const target = (e.target as HTMLElement).closest<HTMLElement>("[data-focus]");
    onCommit(uid, startOfDay(day), target?.dataset.focus ?? null);
  }

  const HOUR = 48;
  const GUTTER = 56;
  /** Narrower than this, fewer days fit and the strip shows what fits. */
  const MIN_COL = 100;
  /** Drag steps. */
  const SNAP_MIN = 15;
  const LONG_PRESS_MS = 450;
  /** Below this height an entry shows title and start time in one line. */
  const SHORT_PX = 31;
  const hours = Array.from({ length: 24 }, (_, i) => i);

  const days = $derived(Array.from({ length: count + 2 * STRIP_BUFFER }, (_, i) => addDays(start, i - STRIP_BUFFER)));

  /** Scrolls both ways; the day header and the time labels stay in place. */
  let scroller: HTMLDivElement;
  let width = $state(0);
  let now = $state(new Date());

  const colW = $derived(Math.max(count > 1 ? MIN_COL : 0, (width - GUTTER) / count) || MIN_COL);
  const visibleCount = $derived(Math.max(1, Math.min(count, Math.round((width - GUTTER) / colW))));
  const lastVisible = $derived(addDays(start, visibleCount - 1));

  onMount(() => {
    scroller.scrollTop = HOUR * 7 - 8;
    const t = setInterval(() => (now = new Date()), 30_000);
    const ro = new ResizeObserver(() => (width = scroller.clientWidth));
    ro.observe(scroller);
    // While dragging with a finger, the page must not scroll (needs a non-passive listener).
    const noScroll = (e: TouchEvent) => {
      if (drag) e.preventDefault();
    };
    scroller.addEventListener("touchmove", noScroll, { passive: false });
    scroller.addEventListener("pointerdown", swipeStart);
    return () => {
      clearInterval(t);
      ro.disconnect();
      scroller.removeEventListener("touchmove", noScroll);
      scroller.removeEventListener("pointerdown", swipeStart);
    };
  });

  // ---- Sideways scrolling ------------------------------------------------
  // The first visible day sits at the left edge; the buffer days are off screen.
  // Runs right after the DOM update, before paint, so re-centering does not flicker.
  $effect(() => {
    const left = STRIP_BUFFER * colW;
    void start;
    glideTo = null; // put in place: a glide that was under way has no target any more
    if (scroller && Math.abs(scroller.scrollLeft - left) > 1) {
      programmatic = true;
      scroller.scrollLeft = left;
    }
  });

  let programmatic = false;
  let settleTimer = 0;
  // Trackpads and wheels keep sending momentum events, so the strip waits until
  // scrolling has really ended, then glides to the nearest day and only then
  // re-centers.
  function onScroll() {
    if (programmatic) {
      programmatic = false;
      // Anywhere else, it is a late step of a glide that was just ended: settle again.
      if (Math.abs(scroller.scrollLeft - STRIP_BUFFER * colW) <= 1) return;
    }
    clearTimeout(settleTimer);
    if (glideTo !== null && Math.abs(scroller.scrollLeft - glideTo) <= 1) return settle();
    settleTimer = window.setTimeout(settle, 220);
  }

  function settle() {
    // The timer can outlive the view: scrolled, then switched to the tasks.
    if (drag || swipe?.on || !scroller) return;
    glideTo = null;
    const idx = Math.round(scroller.scrollLeft / colW);
    const target = idx * colW;
    if (Math.abs(scroller.scrollLeft - target) > 1) {
      scroller.scrollTo({ left: target, behavior: "smooth" });
      return; // the smooth scroll ends in another settle()
    }
    if (idx !== STRIP_BUFFER && days[idx]) onStart(days[idx]);
  }

  // Touch: the browser scrolls up and down only (`touch-action: pan-y`). One scroll
  // area for both directions has no axis of its own, so a slanted fling through the
  // day used to end on the next one. Sideways, the strip follows the finger here.
  interface Swipe {
    id: number;
    x0: number;
    y0: number;
    /** Going sideways: the strip follows from `left`, where the finger was at `from`. */
    on: boolean;
    from: number;
    left: number;
    samples: Sample[];
  }
  let swipe: Swipe | null = null;
  /** Where the strip glides to after a swipe. */
  let glideTo: number | null = null;

  function swipeStart(e: PointerEvent) {
    if (e.pointerType === "mouse" || !e.isPrimary) return;
    // Touched while still gliding: there at once, or scrolling would stop it halfway.
    if (glideTo !== null) {
      scroller.scrollLeft = glideTo;
      clearTimeout(settleTimer);
      settle();
    }
    if (drag) return;
    swipe = { id: e.pointerId, x0: e.clientX, y0: e.clientY, on: false, from: 0, left: 0, samples: [{ x: e.clientX, t: e.timeStamp }] };
  }

  function swipeMove(e: PointerEvent) {
    if (!swipe || e.pointerId !== swipe.id) return;
    // A long press took over, or the browser scrolls.
    if (drag) return void (swipe = null);
    swipe.samples = track(swipe.samples, { x: e.clientX, t: e.timeStamp });
    if (!swipe.on) {
      const axis = axisOf(e.clientX - swipe.x0, e.clientY - swipe.y0);
      if (!axis) return;
      if (axis === "y") return void (swipe = null);
      swipe.on = true;
      swipe.from = e.clientX;
      swipe.left = scroller.scrollLeft;
    }
    scroller.scrollLeft = swipe.left - (e.clientX - swipe.from);
  }

  /** `e`: null if the gesture was taken away; the strip then goes back. */
  function swipeEnd(e: PointerEvent | null) {
    const s = swipe;
    swipe = null;
    if (!s?.on) return;
    const n = e ? daysSwiped(e.clientX - s.x0, e.clientY - s.y0, speedOf(s.samples, e.timeStamp), colW, visibleCount) : 0;
    const target = (STRIP_BUFFER + n) * colW;
    if (Math.abs(scroller.scrollLeft - target) <= 1) return settle();
    glideTo = target;
    scroller.scrollTo({ left: target, behavior: "smooth" });
  }

  // ---- Layout --------------------------------------------------------------
  interface Placed {
    item: CalItem;
    top: number;
    height: number;
    left: number;
    width: number;
    start: Date;
    end: Date;
  }

  /** Shortest height an entry is drawn with: a quarter hour, like Google Calendar. */
  const MIN_MS = SNAP_MIN * 60_000;

  /** End as drawn: work going on reaches up to now and grows with it. */
  function endOf(i: CalItem): number {
    const e = Date.parse(i.end);
    return i.status === "running" ? Math.max(e, now.getTime()) : e;
  }

  /** Timed items with parsed times, sorted; parsed once per data change (and
   *  per clock tick, for the growing block of the work going on). */
  const timedItems = $derived(
    items
      .filter((i) => !i.all_day)
      .map((item) => ({ item, s: Date.parse(item.start), e: endOf(item) }))
      .sort((a, b) => a.s - b.s || b.e - a.e),
  );

  /** Timed items of one day, laid out side by side where they overlap. Entries
   *  shorter than a quarter hour still take a quarter hour of space, so their
   *  neighbours move aside instead of being covered. */
  function layout(day: Date): Placed[] {
    const d0 = startOfDay(day).getTime();
    const d1 = addDays(startOfDay(day), 1).getTime();
    const timed = timedItems
      .filter((x) => x.e > d0 && x.s < d1)
      .map((x) => ({ ...x, v: Math.max(x.e, x.s + MIN_MS) }));

    const out: Placed[] = [];
    let cluster: { x: (typeof timed)[number]; col: number }[] = [];
    let clusterEnd = 0;
    const flush = () => {
      const cols = Math.max(0, ...cluster.map((c) => c.col)) + 1;
      for (const { x, col } of cluster) {
        const s = Math.max(x.s, d0);
        const e = Math.min(x.v, d1);
        out.push({
          item: x.item,
          top: ((s - d0) / 3_600_000) * HOUR,
          height: Math.max(((e - s) / 3_600_000) * HOUR - 1, 6),
          left: col / cols,
          width: 1 / cols,
          start: new Date(x.s),
          end: new Date(x.e),
        });
      }
      cluster = [];
    };
    for (const x of timed) {
      if (cluster.length && x.s >= clusterEnd) flush();
      const used = new Set(cluster.filter((c) => c.x.v > x.s).map((c) => c.col));
      let col = 0;
      while (used.has(col)) col++;
      cluster.push({ x, col });
      clusterEnd = Math.max(clusterEnd, x.v);
    }
    if (cluster.length) flush();
    return out;
  }

  function allDay(day: Date): CalItem[] {
    const d0 = startOfDay(day).getTime();
    const d1 = addDays(startOfDay(day), 1).getTime();
    return (
      items
        .filter((i) => i.all_day && Date.parse(i.end) > d0 && Date.parse(i.start) < d1)
        // States first, so that a bar over several days keeps its line.
        .sort((a, b) => Number(b.kind === "state") - Number(a.kind === "state") || Date.parse(a.start) - Date.parse(b.start))
    );
  }

  /** Per column, computed once per change of days or data (not per render). */
  const layouts = $derived(days.map(layout));
  const allDays = $derived(days.map(allDay));

  const nowTop = $derived(((now.getHours() * 60 + now.getMinutes()) / 60) * HOUR);

  const keyOf = (i: CalItem) => `${i.uid}@${i.start}`;
  /** Task blocks (not the one growing right now), local events (of a series,
   *  the occurrence moves alone), and Google events the user may change. */
  const editable = (i: CalItem) =>
    (i.kind === "block" && i.status !== "running") || (i.kind === "event" && i.editable && (!i.recurring || i.origin === "local"));

  function classes(i: CalItem): string {
    const c = ["ev", i.kind, i.busy ? "busy" : "free"];
    if (isFocus(i)) c.push("focus");
    if (i.status) c.push(i.status);
    if (i.done) c.push("checked");
    if (isFocus(i) && lateDays.has(i.day ?? "") && i.status === "planned") c.push("late");
    if (endOf(i) < now.getTime()) c.push("past");
    if (highlight && (i.uid === highlight || i.task_uid === highlight)) c.push("highlight");
    if (editable(i)) c.push("editable");
    if (drag?.moved && drag.key === keyOf(i)) c.push("dragging");
    if (armed === i.uid) c.push("armed");
    return c.join(" ");
  }

  /** What a screen reader (and UI automation) gets for an entry. */
  function describe(i: CalItem, s: Date, e: Date): string {
    const parts = [
      i.title || t("common.untitledPlain"),
      i.all_day ? t("strip.allDay", { day: fmtDayMonth(s) }) : fmtRange(s, e),
      t(isFocus(i) ? "strip.focus" : i.kind === "state" ? "strip.state" : i.kind === "block" ? "strip.block" : i.origin === "google" ? "strip.googleEvent" : "strip.event"),
      accountLabel(i.account),
      t(i.busy ? "common.busy" : "common.free"),
    ];
    if (readable(i)) parts.push(t("strip.plain"));
    if (i.location) parts.push(t("pop.location", { location: i.location }));
    if (i.recurring) parts.push(t("strip.recurring"));
    if (i.pinned) parts.push(t("strip.pinned"));
    if (i.fixed) parts.push(t("card.fixed"));
    if (i.status === "missed" || i.status === "running" || i.status === "worked") parts.push(t(`strip.${i.status}`));
    if (i.done && i.kind === "event") parts.push(t("strip.checked"));
    if (isFocus(i) && lateDays.has(i.day ?? "")) parts.push(t("strip.late"));
    if (i.lines_total > 0) parts.push(t("checklist.progress", { done: i.lines_done, total: i.lines_total }));
    if (i.next_line && i.status !== "worked") parts.push(t("checklist.next", { line: i.next_line }));
    return parts.join(", ");
  }

  // ---- Doing the work ----------------------------------------------------------
  function act(e: MouseEvent, f: (anchor: DOMRect) => void) {
    e.stopPropagation();
    const box = (e.currentTarget as HTMLElement).closest(".acts")?.previousElementSibling ?? e.currentTarget;
    f((box as HTMLElement).getBoundingClientRect());
  }

  // ---- Drag and drop -------------------------------------------------------
  interface Drag {
    item: CalItem;
    key: string;
    mode: "move" | "resize";
    x0: number;
    y0: number;
    s0: Date;
    e0: Date;
    dMin: number;
    dDay: number;
    moved: boolean;
  }
  let drag = $state<Drag | null>(null);
  const hasAllDay = $derived(allDays.some((d) => d.length > 0) || (drag?.item.all_day ?? false));
  /** Touch: waiting for the long press. */
  let pressing: Drag | null = null;
  let pressTimer = 0;
  /** Touch: UID of the entry that shows its handle after a long press (stays
   *  with it when it moves). */
  let armed = $state<string | null>(null);
  let disarmedAt = 0;
  /** The click that ends a drag or long press is not a click. */
  let swallowClick = false;

  function pointerDown(e: PointerEvent, item: CalItem) {
    if (!editable(item) || e.button !== 0) return;
    const d: Drag = {
      item,
      key: keyOf(item),
      mode: (e.target as HTMLElement).closest(".handle") ? "resize" : "move",
      x0: e.clientX,
      y0: e.clientY,
      s0: new Date(item.start),
      e0: new Date(item.end),
      dMin: 0,
      dDay: 0,
      moved: false,
    };
    if (e.pointerType === "mouse" || armed === item.uid) {
      drag = d;
      return;
    }
    // Touch: the finger scrolls unless it rests on the entry for a moment.
    clearTimeout(pressTimer);
    pressing = d;
    pressTimer = window.setTimeout(() => {
      if (!pressing) return;
      armed = pressing.item.uid;
      drag = pressing;
      pressing = null;
      swallowClick = true;
      navigator.vibrate?.(15);
    }, LONG_PRESS_MS);
  }

  function pointerMove(e: PointerEvent) {
    swipeMove(e);
    if (mark) return markMove(e);
    if (pressing) {
      if (Math.hypot(e.clientX - pressing.x0, e.clientY - pressing.y0) > 8) {
        clearTimeout(pressTimer);
        pressing = null;
      }
      return;
    }
    if (!drag) return;
    const dx = e.clientX - drag.x0;
    const dy = e.clientY - drag.y0;
    if (!drag.moved && Math.hypot(dx, dy) < 4) return;
    drag.moved = true;
    drag.dMin = drag.item.all_day ? 0 : Math.round(((dy / HOUR) * 60) / SNAP_MIN) * SNAP_MIN;
    drag.dDay = drag.mode === "move" ? Math.round(dx / colW) : 0;
  }

  async function pointerUp(e: PointerEvent) {
    if (e.pointerId === swipe?.id) swipeEnd(e);
    if (mark) return markEnd();
    clearTimeout(pressTimer);
    pressing = null;
    const d = drag;
    drag = null;
    if (!d) return;
    if (d.moved) swallowClick = true;
    // Only the click belonging to this gesture is swallowed.
    setTimeout(() => (swallowClick = false), 0);
    if (!d.moved) return;
    const [s, end] = preview(d);
    if (s.getTime() !== d.s0.getTime() || end.getTime() !== d.e0.getTime()) await onReschedule(d.item, s, end);
  }

  // Touch: once an entry is held (long press), the finger moves it instead of
  // scrolling the page. Without this the browser starts scrolling, cancels the
  // gesture (pointercancel) and the move is lost. Needs a non-passive listener.
  $effect(() => {
    const hold = (e: TouchEvent) => {
      if (drag) e.preventDefault();
    };
    window.addEventListener("touchmove", hold, { passive: false });
    return () => window.removeEventListener("touchmove", hold);
  });

  function pointerCancel(e: PointerEvent) {
    if (e.pointerId === swipe?.id) swipeEnd(null);
    mark = null;
    clearTimeout(pressTimer);
    pressing = null;
    drag = null;
  }

  /** Touching anything but the armed entry puts its handle away. */
  function anyPointerDown(e: PointerEvent) {
    if (armed && !(e.target as HTMLElement).closest(`[data-uid="${CSS.escape(armed)}"]`)) {
      armed = null;
      disarmedAt = Date.now();
    }
  }

  function preview(d: Drag): [Date, Date] {
    if (d.mode === "resize") {
      const end = new Date(d.e0.getTime() + d.dMin * 60_000);
      const min = new Date(d.s0.getTime() + SNAP_MIN * 60_000);
      return [d.s0, end < min ? min : end];
    }
    const s = addDays(d.s0, d.dDay);
    s.setMinutes(s.getMinutes() + d.dMin);
    const e = addDays(d.e0, d.dDay);
    e.setMinutes(e.getMinutes() + d.dMin);
    return [s, e];
  }

  /** Where the dragged entry would land, drawn as a ghost. */
  const ghost = $derived.by(() => {
    if (!drag?.moved) return null;
    const [s, e] = preview(drag);
    const d0 = startOfDay(s);
    const top = ((s.getTime() - d0.getTime()) / 3_600_000) * HOUR;
    const bottom = Math.min(((e.getTime() - d0.getTime()) / 3_600_000) * HOUR, HOUR * 24);
    return { item: drag.item, day: d0, s, e, top, height: Math.max(bottom - top - 1, HOUR / 4 - 1) };
  });

  function click(e: MouseEvent, item: CalItem) {
    e.stopPropagation();
    if (swallowClick) {
      swallowClick = false;
      return;
    }
    onSelect(item, (e.currentTarget as HTMLElement).getBoundingClientRect());
  }

  /** Click on empty space: new event at that half hour. */
  // ---- Marking a new event (mouse) -------------------------------------------
  // Like Google Calendar: press in free time, drag over the span, release, and
  // the editor opens for it. Touch keeps scrolling; a tap still creates one.
  interface Mark {
    day: Date;
    col: HTMLElement;
    y0: number;
    m0: number;
    m1: number;
    moved: boolean;
  }
  let mark = $state<Mark | null>(null);

  function minuteAt(col: HTMLElement, clientY: number, round: (x: number) => number): number {
    const y = clientY - col.getBoundingClientRect().top;
    return Math.max(0, Math.min(24 * 60, round(((y / HOUR) * 60) / SNAP_MIN) * SNAP_MIN));
  }

  function markStart(e: PointerEvent, day: Date) {
    if (e.pointerType !== "mouse" || e.button !== 0) return;
    if ((e.target as HTMLElement).closest(".ev, .acts")) return;
    const col = e.currentTarget as HTMLElement;
    const m = minuteAt(col, e.clientY, Math.floor);
    mark = { day, col, y0: e.clientY, m0: m, m1: m, moved: false };
  }

  /** The marked span in minutes of its day: at least one step long. */
  function markSpan(m: Mark): [number, number] {
    const a = Math.min(m.m0, m.m1);
    const b = Math.max(m.m0, m.m1);
    return [a, Math.max(b, a + SNAP_MIN)];
  }

  function markMove(e: PointerEvent) {
    if (!mark) return;
    if (!mark.moved && Math.abs(e.clientY - mark.y0) < 4) return;
    mark.moved = true;
    // The end follows the pointer, rounded to the next step below the start too.
    mark.m1 = minuteAt(mark.col, e.clientY, e.clientY >= mark.y0 ? Math.ceil : Math.floor);
  }

  function markEnd() {
    const m = mark;
    mark = null;
    if (!m?.moved) return;
    swallowClick = true;
    setTimeout(() => (swallowClick = false), 0);
    const [a, b] = markSpan(m);
    const s = startOfDay(m.day);
    s.setMinutes(a);
    const end = startOfDay(m.day);
    end.setMinutes(b);
    onCreate(s, false, end);
  }

  function create(e: MouseEvent, day: Date) {
    // Not after a drag (the release may land on empty space) or after putting a handle away.
    if ((e.target as HTMLElement).closest(".ev") || swallowClick || Date.now() - disarmedAt < 600) return;
    const y = e.clientY - (e.currentTarget as HTMLElement).getBoundingClientRect().top;
    const minutes = Math.floor(((y / HOUR) * 60) / 30) * 30;
    const s = startOfDay(day);
    s.setMinutes(minutes);
    onCreate(s, false);
  }
</script>

<svelte:window onpointermove={pointerMove} onpointerup={pointerUp} onpointercancel={pointerCancel} onpointerdowncapture={anyPointerDown} />

<div
  class={["grid", { dragging: drag?.moved, marking: mark?.moved }]}
  role="region"
  aria-label={visibleCount > 1
    ? t("strip.rangeTo", { from: fmtDayMonth(start), to: fmtDayMonth(lastVisible) })
    : t("strip.range", { from: fmtDayMonth(start) })}
  style="--cols: {days.length}; --col: {colW}px; --hour: {HOUR}px"
>
  <div class="scroll" bind:this={scroller} onscroll={onScroll}>
    <div class="canvas">
      <div class="top">
        <div class="head">
          <div class="gutter tz" aria-hidden="true">GMT{now.getTimezoneOffset() <= 0 ? "+" : "−"}{Math.abs(now.getTimezoneOffset() / 60)}</div>
          <!-- Columns are keyed by position: navigating only updates their content.
               Re-ordering 21 columns under the sticky header left WebKit with
               half-painted frames (empty day heads, a cut-off grid). -->
          {#each days as day, col (col)}
            {const c = $derived(committed.get(dayKey(day)))}
            <button
              class={["dayhead", { today: sameDay(day, now), drop: dropDay === dayKey(day), late: lateDays.has(dayKey(day)) }]}
              onclick={() => onCreate(startOfDay(day), true)}
              ondragover={(e) => dragOver(e, day)}
              ondragleave={() => (dropDay = null)}
              ondrop={(e) => drop(e, day)}
              aria-label={t("strip.dayHead", { day: fmtDayMonth(day), today: sameDay(day, now) ? t("strip.today") : "" }) +
                (c ? ", " + tn("strip.committed", c.n, { n: c.n }) : "")}
              title={t("strip.newAllDay")}
            >
              <span class="wd" aria-hidden="true">{fmtWeekday(day)}</span>
              <span class="num" aria-hidden="true">{day.getDate()}</span>
              {#if c}<span class="committed" aria-hidden="true">{tn("strip.committed", c.n, { n: c.n })}</span>{/if}
            </button>
          {/each}
        </div>

        {#if hasAllDay}
          <div class="allday">
            <div class="gutter"></div>
            {#each days as day, col (col)}
              <div class="adcell" role="group" aria-label={t("strip.allDayCell", { day: fmtDayMonth(day) })}>
                {#each allDays[col] as item (keyOf(item))}
                  <button
                    class={[classes(item), { from: Date.parse(item.start) >= day.getTime(), to: Date.parse(item.end) <= addDays(day, 1).getTime() }]}
                    style={accountStyle(item.account)}
                    data-uid={item.uid}
                    onclick={(e) => click(e, item)}
                    onpointerdown={(e) => pointerDown(e, item)}
                    aria-label={describe(item, new Date(item.start), new Date(item.end))}
                  >{#if Date.parse(item.start) >= day.getTime() || col === STRIP_BUFFER || day.getDay() === 1}{item.title || t("common.untitled")}{/if}</button>
                {/each}
                {#if ghost && ghost.item.all_day && sameDay(ghost.day, day)}
                  <div class="ev ghost {ghost.item.kind}" style={accountStyle(ghost.item.account)} aria-hidden="true">{ghost.item.title}</div>
                {/if}
              </div>
            {/each}
          </div>
        {/if}
      </div>

      <div class="body">
        <div class="inner" style="height: {HOUR * 24}px">
          <div class="gutter labels" aria-hidden="true">
            {#each hours as h (h)}
              {#if h > 0}<span style="top: {h * HOUR}px">{String(h).padStart(2, "0")}:00</span>{/if}
            {/each}
          </div>
          {#each days as day, col (col)}
            <!-- Mouse shortcut; keyboard users create events with "e". -->
            <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
            <div
              class={["col", { weekend: day.getDay() === 0 || day.getDay() === 6, drop: dropDay === dayKey(day) }]}
              ondragover={(e) => dragOver(e, day)}
              ondragleave={() => (dropDay = null)}
              ondrop={(e) => drop(e, day)}
              onclick={(e) => create(e, day)}
              onpointerdown={(e) => markStart(e, day)}
              role="group"
              aria-label={tn("strip.column", layouts[col].length, { day: fmtDayMonth(day) })}
            >
              {#each layouts[col] as p (keyOf(p.item) + day.getTime())}
                <!-- Short entries (under ~40 min) get one line: "Title, 10:00", like Google Calendar. -->
                <button
                  class={[classes(p.item), { short: p.height < SHORT_PX }]}
                  data-uid={p.item.uid}
                  data-focus={isFocus(p.item) && p.item.status === "planned" ? p.item.uid : undefined}
                  style="{accountStyle(p.item.account)}; top: {p.top}px; height: {p.height}px; left: calc({p.left * 100}% + 1px); width: calc({p.width * 100}% - 4px){p.height < SHORT_PX ? `; --h: ${p.height}px` : ''}"
                  onclick={(e) => click(e, p.item)}
                  onpointerdown={(e) => pointerDown(e, p.item)}
                  title={p.item.title}
                  aria-label={describe(p.item, p.start, p.end)}
                >
                  <span class="t" aria-hidden="true">{#if p.height < SHORT_PX && readable(p.item)}<span class="open"><Icon name="eye" size={12} stroke={2.4} /></span>{/if}{#if p.height < SHORT_PX && p.item.fixed}<span class="open"><Icon name="lock" size={12} stroke={2.4} /></span>{/if}{p.item.title || t("common.untitled")}{#if p.height < SHORT_PX}<span class="at">, {fmtTime(p.start)}</span>{/if}</span>
                  {#if p.height >= SHORT_PX}
                    <span class="when" aria-hidden="true">{fmtTime(p.start)} – {fmtTime(p.end)}{p.item.location ? ` · ${p.item.location}` : ""}</span>
                  {/if}
                  {#if p.item.kind === "block" && p.item.lines_total > 0 && p.height >= 2 * SHORT_PX}
                    <span class="when lines" aria-hidden="true">{t("checklist.progress", { done: p.item.lines_done, total: p.item.lines_total })}{p.item.next_line && p.item.status !== "worked" ? ` · ${t("checklist.next", { line: p.item.next_line.replace(/\[([^\]]+)\]\([^)]*\)/g, "$1") })}` : ""}</span>
                  {/if}
                  {#if p.height >= SHORT_PX}
                    <span class="marks" aria-hidden="true">
                      {#if readable(p.item)}<Icon name="eye" size={13} stroke={2.2} />{/if}
                      {#if p.item.recurring}<Icon name="repeat" size={13} stroke={2.2} />{/if}
                      {#if p.item.fixed}<Icon name="lock" size={13} stroke={2.2} />{/if}
                      {#if p.item.pinned && p.item.status === "planned"}<Icon name="pin" size={13} stroke={2.2} />{/if}
                      {#if p.item.done}<Icon name="check" size={14} stroke={2.6} />{/if}
                    </span>
                  {/if}
                  {#if editable(p.item) && p.end <= addDays(startOfDay(day), 1)}
                    <span class="handle" aria-hidden="true"></span>
                  {/if}
                </button>
                {const a = $derived(actions(p.item, p.start, now))}
                {#if (a.play || a.check) && !(drag?.moved && drag.key === keyOf(p.item))}
                  <!-- Next to the entry, not inside it: buttons cannot nest. -->
                  <div
                    class={["acts", { tiny: p.height < SHORT_PX }]}
                    style="top: {p.top + (p.height < SHORT_PX ? 0 : 2)}px; left: calc({(p.left + p.width) * 100}% - 5px); --h: {Math.min(p.height, 22)}px"
                  >
                    {#if a.play}
                      <button
                        class={["act play", { pause: a.play === "pause" }]}
                        onclick={(e) => act(e, (r) => onPlay(p.item, r))}
                        title={a.play === "start" ? t("work.start") : t("work.pauseLabel", { title: p.item.title })}
                        aria-label={t(a.play === "start" ? "work.startLabel" : "work.pauseLabel", { title: p.item.title })}
                      ><Icon name={a.play === "start" ? "play" : "pause"} size={12} stroke={2.6} /></button>
                    {/if}
                    {#if a.check}
                      <button
                        class={["act check", { on: a.check === "uncheck" }]}
                        onclick={(e) => act(e, (r) => onCheck(p.item, p.start, r))}
                        aria-pressed={a.check === "uncheck" ? true : undefined}
                        title={t(CHECK_LABEL[a.check], { title: p.item.title })}
                        aria-label={t(CHECK_LABEL[a.check], { title: p.item.title })}
                      ><Icon name="check" size={12} stroke={3} /></button>
                    {/if}
                  </div>
                {/if}
              {/each}
              {#if ghost && !ghost.item.all_day && sameDay(ghost.day, day)}
                <div
                  class="ev ghost {ghost.item.kind} {ghost.item.busy ? 'busy' : 'free'}"
                  style="{accountStyle(ghost.item.account)}; top: {ghost.top}px; height: {ghost.height}px; left: 1px; width: calc(100% - 4px)"
                  aria-hidden="true"
                >
                  <span class="t">{ghost.item.title}</span>
                  <span class="when">{fmtTime(ghost.s)} – {fmtTime(ghost.e)}</span>
                </div>
              {/if}
              {#if draft && draft.start < addDays(startOfDay(day), 1) && draft.end > startOfDay(day)}
                {const from = $derived(Math.max(0, (draft.start.getTime() - startOfDay(day).getTime()) / 3_600_000))}
                {const to = $derived(Math.min(24, (draft.end.getTime() - startOfDay(day).getTime()) / 3_600_000))}
                <div class="ev draft" style="top: {from * HOUR}px; height: {Math.max(HOUR / 4, (to - from) * HOUR) - 1}px; left: 1px; width: calc(100% - 4px)" aria-hidden="true">
                  <span class="t">{draft.title || t("event.new")}</span>
                  <span class="when">{fmtTime(draft.start)} – {fmtTime(draft.end)}</span>
                </div>
              {/if}
              {#if mark?.moved && sameDay(mark.day, day)}
                {const [a, b] = $derived(markSpan(mark))}
                {const ms = $derived(new Date(startOfDay(day).getTime() + a * 60_000))}
                {const me = $derived(new Date(startOfDay(day).getTime() + b * 60_000))}
                <div class="ev ghost marked" style="top: {(a / 60) * HOUR}px; height: {((b - a) / 60) * HOUR - 1}px; left: 1px; width: calc(100% - 4px)" aria-hidden="true">
                  <span class="t">{t("common.untitled")}</span>
                  <span class="when">{fmtTime(ms)} – {fmtTime(me)}</span>
                </div>
              {/if}
              {#if sameDay(day, now)}
                <div class="now" style="top: {nowTop}px" aria-hidden="true"></div>
              {/if}
            </div>
          {/each}
        </div>
      </div>
    </div>
  </div>
</div>

<style>
  .grid {
    --gutter: 56px;
    height: 100%;
    min-width: 0;
  }
  .grid.dragging {
    cursor: grabbing;
  }
  /* One scroll area for both directions; the day header stays on top, the time
     labels on the left. */
  .scroll {
    height: 100%;
    overflow: auto;
    overscroll-behavior-x: contain;
    /* A finger scrolls up and down; sideways see `swipeMove`. */
    touch-action: pan-y pinch-zoom;
    scroll-padding-left: var(--gutter);
  }
  .canvas {
    width: calc(var(--gutter) + var(--cols) * var(--col));
  }
  .top {
    position: sticky;
    top: 0;
    z-index: 8;
    background: var(--surface);
  }
  .gutter {
    position: sticky;
    left: 0;
    /* Above everything in the columns: days scroll away under it. */
    z-index: 7;
    background: var(--surface);
  }
  .head,
  .allday {
    display: grid;
    grid-template-columns: var(--gutter) repeat(var(--cols), var(--col));
  }
  .top {
    border-bottom: 1px solid var(--line);
  }
  .tz {
    font-size: 11px;
    color: var(--text-soft);
    display: flex;
    align-items: flex-end;
    justify-content: flex-end;
    padding: 0 8px 6px 0;
  }
  .dayhead {
    display: flex;
    flex-direction: column;
    align-items: center;
    padding: 8px 0 6px;
    gap: 2px;
    border: 0;
    background: none;
    border-radius: var(--radius);
  }
  .dayhead:hover {
    background: var(--bg-hover);
  }
  .wd {
    font-size: 13px;
    font-weight: 600;
    color: var(--text-soft);
  }
  .num {
    font-size: 22px;
    font-weight: 500;
    width: 44px;
    height: 44px;
    display: grid;
    place-items: center;
    border-radius: 50%;
  }
  .today .wd {
    color: var(--accent);
  }
  .today .num {
    background: var(--accent);
    color: var(--on-accent);
    font-weight: 600;
  }
  .adcell {
    padding: 0 0 4px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .adcell .ev {
    position: static;
    display: block;
    height: 22px;
    margin: 0;
    padding: 0 8px;
    line-height: 22px;
    font-weight: 600;
    white-space: nowrap;
    text-overflow: ellipsis;
    border-radius: 0;
  }
  .adcell .ev.from {
    margin-left: 3px;
    border-radius: 8px 0 0 8px;
  }
  .adcell .ev.to {
    margin-right: 3px;
    border-radius: 0 8px 8px 0;
  }
  .adcell .ev.from.to {
    border-radius: 8px;
  }
  .body {
    position: relative;
  }
  .inner {
    display: grid;
    grid-template-columns: var(--gutter) repeat(var(--cols), var(--col));
    position: relative;
  }
  .labels span {
    position: absolute;
    right: 8px;
    transform: translateY(-50%);
    font-size: 12px;
    font-variant-numeric: tabular-nums;
    color: var(--text-soft);
  }
  /* Hour lines as a background instead of 24 elements per column (fewer
     nodes to lay out and paint while scrolling sideways). */
  .col {
    position: relative;
    cursor: cell;
    border-left: 1px solid var(--line);
    min-width: 0;
    background-image: repeating-linear-gradient(to bottom, var(--line-soft) 0 1px, transparent 1px var(--hour));
  }
  .col.weekend {
    background-color: color-mix(in srgb, var(--bg) 55%, var(--surface));
  }
  .ev {
    --fill: color-mix(in srgb, var(--acc, var(--cal-0)) var(--tint), var(--surface));
    position: absolute;
    display: flex;
    flex-direction: column;
    align-items: stretch;
    text-align: left;
    overflow: hidden;
    border: 0;
    border-radius: 10px;
    padding: 4px 8px;
    font-size: 12px;
    line-height: 1.3;
    /* Dark text in the calendar's own hue: readable on every tint. */
    color: color-mix(in srgb, var(--acc, var(--cal-0)) var(--ink), var(--text));
    background: var(--fill);
    box-shadow: 0 0 0 1px var(--surface);
  }
  .ev.editable {
    cursor: grab;
  }
  .ev:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
    z-index: 4;
  }
  .ev:hover {
    box-shadow: 0 4px 14px rgb(27 27 60 / 22%);
    z-index: 2;
  }
  .ev .t {
    font-weight: 600;
    font-size: 13px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    max-width: 100%;
  }
  .open {
    display: inline-block;
    vertical-align: -1px;
    margin-right: 4px;
  }
  .marks {
    position: absolute;
    right: 6px;
    bottom: 5px;
    display: flex;
    gap: 3px;
  }
  /* One line that fills the box; font shrinks with very short entries. */
  .ev.short {
    justify-content: center;
    padding: 0 6px;
    line-height: 1.1;
  }
  .ev.short .t {
    font-size: min(12px, calc(var(--h) - 1px));
  }
  .ev .lines {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    max-width: 100%;
  }
  .ev.short .at {
    font-weight: 400;
    opacity: 0.9;
  }
  .ev.short .handle {
    height: 4px;
  }
  .ev .when {
    opacity: 0.9;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    max-width: 100%;
  }
  .ev.event.free {
    background: var(--surface);
    color: var(--text);
    box-shadow: inset 0 0 0 1.5px color-mix(in srgb, var(--acc) 55%, var(--surface));
  }
  /* States lie behind the day rather than taking time. */
  .ev.state {
    background: var(--state-bg);
    color: var(--state-text);
    cursor: pointer;
  }
  .ev.block {
    background: var(--task-free-bg);
    color: var(--task-free-text);
  }
  /* Focus time under pressure is busy for others too. */
  .ev.block.focus.busy:not(.missed) {
    box-shadow:
      inset 4px 0 0 var(--accent),
      0 0 0 1px var(--surface);
  }
  .ev.late {
    outline: 2px solid var(--danger);
    outline-offset: -2px;
  }
  /* Reality: worked time carries a check mark, the work going on is
     filled, grows and breathes, a missed plan is only an outline. */
  .ev.block.running {
    background: var(--accent);
    color: var(--on-accent);
    animation: breathe 2.4s ease-in-out infinite;
  }
  .ev.block.missed {
    background: var(--surface);
    color: var(--text-soft);
    border: 1.5px dashed var(--text-soft);
    box-shadow: none;
  }
  .ev.block.missed .t {
    text-decoration: line-through;
  }
  .ev.block.focus.missed .t {
    text-decoration: none;
  }
  .dayhead.drop,
  .col.drop {
    background: color-mix(in srgb, var(--accent) 12%, transparent);
    outline: 2px dashed color-mix(in srgb, var(--accent) 60%, transparent);
    outline-offset: -2px;
  }
  .dayhead.late .committed {
    color: var(--danger);
    font-weight: 600;
  }
  .committed {
    font-size: 11px;
    color: var(--text-soft);
  }
  @keyframes breathe {
    50% {
      filter: brightness(1.12);
    }
  }
  /* ▶ / ⏸ / ✓ at the top right of an entry. */
  .acts {
    position: absolute;
    z-index: 4;
    display: flex;
    gap: 2px;
    transform: translateX(-100%);
    pointer-events: none;
  }
  .act {
    pointer-events: auto;
    width: 20px;
    height: 20px;
    padding: 0;
    border: 0;
    border-radius: 50%;
    display: grid;
    place-items: center;
    font-size: 11px;
    line-height: 1;
    cursor: pointer;
    background: color-mix(in srgb, var(--surface) 88%, transparent);
    color: var(--text);
    box-shadow: 0 0 0 1px var(--line);
    transition:
      transform 0.12s ease,
      background 0.12s ease;
  }
  .acts.tiny .act {
    width: var(--h);
    height: var(--h);
    font-size: calc(var(--h) * 0.55);
  }
  .act:hover {
    transform: scale(1.15);
  }
  .act:active {
    transform: scale(0.9);
  }
  .act.check:hover,
  .act.check.on {
    background: var(--ok);
    color: var(--bg);
  }
  .act.play:hover {
    background: var(--accent);
    color: var(--on-accent);
  }
  /* Touch screens: a bigger target, without growing the drawing. */
  @media (pointer: coarse) {
    .act {
      position: relative;
    }
    .act::after {
      content: "";
      position: absolute;
      inset: -8px;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .ev.block.running {
      animation: none;
    }
  }
  /* What is over steps back, whatever its kind. */
  /* Everything that is over, whatever its kind or state. */
  .ev.past {
    filter: var(--past);
  }
  /* On the darker ground only the plain text colour is easy to read. */
  .ev.past:is(.event, .block, .state) {
    color: var(--text);
  }
  .ev.past .when,
  .ev.past .at {
    opacity: 1;
  }
  .ev.past:hover {
    filter: var(--past-hover);
  }
  .ev.highlight {
    z-index: 4;
    animation: pulse 1.2s ease-in-out 3;
  }
  .ev.dragging {
    opacity: 0.35;
  }
  .grid.marking {
    cursor: ns-resize;
    user-select: none;
  }
  .ev.ghost.marked {
    background: var(--accent);
    color: var(--on-accent);
  }
  .ev.draft {
    --acc: var(--accent);
    z-index: 3;
    pointer-events: none;
    box-shadow: 0 0 0 2px var(--accent);
  }
  .ev.ghost {
    z-index: 6;
    pointer-events: none;
    box-shadow: var(--shadow);
    opacity: 0.95;
  }
  .ev.armed {
    /* A held entry follows the finger; the page does not scroll under it. */
    touch-action: none;
    z-index: 4;
    box-shadow:
      0 0 0 2px var(--surface),
      0 0 0 4px var(--accent);
    overflow: visible;
  }
  /* Bottom edge: drag to change the end. Thin for the mouse; after a long
     press on touch it becomes a round handle like in Google Calendar. */
  .handle {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    height: 7px;
    cursor: ns-resize;
  }
  .ev.armed .handle {
    left: 50%;
    bottom: -12px;
    width: 24px;
    height: 24px;
    margin-left: -12px;
    border-radius: 50%;
    background: var(--surface);
    border: 3px solid var(--accent);
  }
  @keyframes pulse {
    50% {
      box-shadow: 0 0 0 4px var(--accent);
    }
  }
  .now {
    position: absolute;
    left: -1px;
    right: 0;
    border-top: 2px solid var(--now);
    z-index: 3;
    pointer-events: none;
  }
  .now::before {
    content: "";
    position: absolute;
    left: -6px;
    top: -7px;
    width: 12px;
    height: 12px;
    border-radius: 50%;
    background: var(--now);
  }
  /* Phones: weekday and date in one low line. */
  @media (max-width: 760px) {
    .dayhead {
      flex-direction: row;
      justify-content: center;
      align-items: baseline;
      gap: 5px;
      padding: 4px 0 6px;
    }
    .num,
    .today .num {
      width: auto;
      height: auto;
      display: inline;
      background: none;
      font-size: 14px;
      font-weight: 600;
      color: inherit;
    }
    .today .num {
      padding: 1px 6px;
      margin: 0 -2px;
      border-radius: 10px;
      background: var(--accent);
      color: var(--on-accent);
    }
    .tz {
      color: transparent;
    }
    /* Room for the round button over the last hours. */
    .body {
      padding-bottom: 96px;
    }
  }
</style>
