// Changes the user made that still have to reach Google/Outlook. Every change
// counts up `changed`; a sync takes them along. A change made while a sync runs
// waits for it in the background (`waiting`) instead of failing. After the last
// change of a burst, one sync goes out (debounced), not one per click.

export const changes = $state({
  /** Changes sent to the backend and not finished yet (e.g. waiting for a sync). */
  waiting: 0,
  /** Finished changes since the last successful sync. */
  changed: 0,
});

let listener: (() => void) | null = null;

/** Called after every finished change; the app schedules its sync from here. */
export function onChange(f: () => void) {
  listener = f;
}

/** Runs a change and counts it. */
export async function change<T>(run: () => Promise<T>): Promise<T> {
  changes.waiting++;
  try {
    const result = await run();
    changes.changed++;
    listener?.();
    return result;
  } finally {
    changes.waiting--;
  }
}

/** A sync took `n` changes along. */
export function synced(n: number) {
  changes.changed = Math.max(0, changes.changed - n);
}
