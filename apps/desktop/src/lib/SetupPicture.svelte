<script lang="ts">
  // The picture beside the setup: loose entries that fall into place.
  import { t } from "./i18n/index.svelte";
  import type { FocusHours } from "./api";
  import { weekdayName } from "./rrule";

  let { chaos, connected, hours }: { chaos: boolean; connected: boolean; hours: FocusHours | null } = $props();

  /** Day, hour, length, kind, and how far off it lies in the beginning. */
  const ENTRIES = [
    [0, 9, 1.5, "b", "meeting", -8, 14, -14],
    [1, 11, 1.5, "b", "call", 16, -10, 11],
    [1, 17, 2, "a", "sport", 10, 22, -9],
    [2, 14, 1.5, "a", "dentist", -14, 16, 17],
    [3, 10, 1.5, "b", "meeting", 12, -16, -12],
    [4, 18, 2.5, "a", "cinema", -10, -14, 8],
    [5, 12.5, 2.5, "a", "lunch", -6, 18, 13],
    [6, 15, 2, "a", "walk", 14, 8, -16],
  ] as const;
  const FOCUS = [[0, 11, 2], [2, 9, 2], [4, 9.5, 2]] as const;
  const clock = (time: string) => Number(time.slice(0, 2)) + Number(time.slice(3)) / 60;
  /** The hours as the picture shows them, from 7 to 22: over midnight they go on the next morning. */
  const open = $derived.by((): [number, number, number][] => {
    if (!hours) return [];
    const [from, to] = [clock(hours.from), clock(hours.to)];
    const spans = hours.days.flatMap((d): [number, number, number][] => (to < from ? [[d, from, 24], [(d + 1) % 7, 0, to]] : [[d, from, to]]));
    return spans.map(([d, a, b]): [number, number, number] => [d, Math.max(7, a), Math.min(22, b)]).filter(([, a, b]) => a < b);
  });
  /** Focus time for the picture: where it is, or the first free place in the hours. */
  const focus = $derived.by((): [number, number, number][] => {
    if (!hours) return FOCUS.map(([d, h, l]) => [d, h, l]);
    const out: [number, number, number][] = [];
    for (const [d, from, to] of open.filter(([x]) => x % 2 === 0)) {
      for (let h = from; h + 2 <= to; h += 0.5) {
        if (ENTRIES.some(([day, at, len]) => day === d && at < h + 2 && at + len > h)) continue;
        out.push([d, h, 2]);
        break;
      }
    }
    return out;
  });
  const box = (d: number, h: number, l: number) => `left: calc(${(d / 7) * 100}% + 3px); width: calc(${100 / 7}% - 6px); top: ${((h - 7) / 15) * 100}%; height: calc(${(l / 15) * 100}% - 3px);`;
</script>

<div class={["picture", { chaos }]} aria-hidden="true">
  <div class="card">
    <div class="heads">{#each [0, 1, 2, 3, 4, 5, 6] as d (d)}<span>{weekdayName(d, "short").replace(".", "").slice(0, 2)}</span>{/each}</div>
    <div class="grid">
      {#each open as [d, from, to], i (i)}<i style="left: {(d / 7) * 100}%; width: {100 / 7}%; top: {((from - 7) / 15) * 100}%; bottom: {((22 - to) / 15) * 100}%"></i>{/each}
      {#each ENTRIES as [d, h, l, kind, key, x, y, turn], i (i)}
        <span class={kind} style="{box(d, h, l)} --x: {x}; --y: {y}; --turn: {turn}deg">{t(`setup.pic.${key}`)}</span>
      {/each}
      {#each focus as [d, h, l], i (i)}<span class={["focus", { there: connected }]} style={box(d, h, l)}>{t("strip.focus")}</span>{/each}
    </div>
  </div>
</div>

<style>
  .picture {
    --far: 3px;
    flex: 1 1 50%;
    min-width: 0;
    background: var(--bg);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: clamp(20px, 4vw, 56px);
    overflow: hidden;
  }
  .card {
    width: 100%;
    height: min(680px, 78vh);
    display: flex;
    flex-direction: column;
    background: var(--surface);
    border-radius: 28px;
    padding: 22px 18px 18px;
  }
  .heads {
    display: grid;
    grid-template-columns: repeat(7, minmax(0, 1fr));
    padding-bottom: 10px;
    text-align: center;
    font-size: 14px;
    font-weight: 600;
    color: var(--text-soft);
  }
  .grid {
    flex: 1;
    position: relative;
    border-top: 1px solid var(--line);
    background: repeating-linear-gradient(to right, transparent 0 calc(100% / 7 - 1px), var(--line) calc(100% / 7 - 1px) calc(100% / 7));
  }
  .grid i {
    position: absolute;
    background: var(--bg);
  }
  .grid span {
    position: absolute;
    border-radius: 10px;
    padding: 6px 8px;
    font-size: 12px;
    font-weight: 600;
    line-height: 1.25;
    overflow: hidden;
    overflow-wrap: anywhere;
    background: color-mix(in srgb, var(--c) var(--tint), var(--surface));
    color: color-mix(in srgb, var(--c) var(--ink), var(--text));
    transition: transform 0.7s cubic-bezier(0.2, 0.9, 0.25, 1.15), box-shadow 0.7s, opacity 0.5s;
  }
  .a {
    --c: var(--cal-0);
  }
  .b {
    --c: var(--cal-1);
  }
  .grid .focus {
    background: var(--task-free-bg);
    color: var(--task-free-text);
    opacity: 0;
  }
  .grid .focus.there {
    opacity: 1;
  }
  .chaos .grid span:not(.focus) {
    transform: translate(calc(var(--x) * var(--far)), calc(var(--y) * var(--far))) rotate(var(--turn));
    box-shadow: 0 8px 20px rgb(27 27 60 / 16%);
  }
  @media (max-width: 900px) {
    .picture {
      --far: 1px;
      flex: none;
      height: 180px;
      padding: 16px 24px;
      transition: height 0.4s;
    }
    .picture.chaos {
      height: min(330px, 38vh);
      padding: 32px 24px;
    }
    .card {
      height: 100%;
      border-radius: 18px;
      padding: 10px;
    }
    .heads {
      font-size: 12px;
      padding-bottom: 6px;
    }
    .grid span {
      font-size: 0;
      border-radius: 7px;
      padding: 0;
    }
  }
</style>
