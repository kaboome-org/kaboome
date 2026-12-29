<script lang="ts">
  // Phones: the week above the calendar. Tap a day to go there, swipe for
  // another week; a dot marks days with entries.
  import { dayKey, type CalItem } from "./api";
  import { addDays, fmtDayMonth, sameDay, startOfDay, startOfWeek } from "./dates";
  import { weekdayName } from "./rrule";

  let { start, now, items, onPick }: { start: Date; now: Date; items: CalItem[]; onPick: (day: Date) => void } = $props();

  const days = $derived(Array.from({ length: 7 }, (_, i) => addDays(startOfWeek(start), i)));
  const marked = $derived(new Set(items.filter((i) => i.kind !== "state").map((i) => dayKey(startOfDay(new Date(i.start))))));

  let x0 = 0;
  function swipe(e: TouchEvent) {
    const dx = e.changedTouches[0].clientX - x0;
    if (Math.abs(dx) > 50) onPick(addDays(start, dx < 0 ? 7 : -7));
  }
</script>

<div class="strip" role="group" ontouchstart={(e) => (x0 = e.touches[0].clientX)} ontouchend={swipe}>
  {#each days as d, i (i)}
    {@const on = sameDay(d, start)}
    <button onclick={() => onPick(d)} aria-label={fmtDayMonth(d)} aria-pressed={on} aria-current={sameDay(d, now) ? "date" : undefined}>
      <span class="wd" aria-hidden="true">{weekdayName(i, "short").replace(".", "").slice(0, 2)}</span>
      <span class="num" class:on class:today={sameDay(d, now)}>{d.getDate()}</span>
      <i class:marked={marked.has(dayKey(d))} aria-hidden="true"></i>
    </button>
  {/each}
</div>

<style>
  .strip {
    display: grid;
    grid-template-columns: repeat(7, minmax(0, 1fr));
    padding: 2px 8px 8px;
    flex: none;
  }
  button {
    border: 0;
    background: none;
    padding: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 3px;
  }
  .wd {
    font-size: 12px;
    font-weight: 600;
    color: var(--text-soft);
  }
  .num {
    width: 42px;
    height: 42px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    font-size: 17px;
    font-weight: 600;
  }
  .today {
    color: var(--accent);
    box-shadow: inset 0 0 0 2px var(--accent);
  }
  .num.on {
    background: var(--accent);
    color: var(--on-accent);
  }
  i {
    width: 5px;
    height: 5px;
    border-radius: 50%;
  }
  .marked {
    background: var(--accent);
  }
</style>
