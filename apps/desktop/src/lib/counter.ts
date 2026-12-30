// Counters in the notes of a task ("- [0/60] Push-ups"), set up without knowing how
// they are written. See kaboome-core/src/checklist.rs.

/** The most a counter can be changed by at once (`MAX_ADD` in the core). */
const MAX_ADD = 1000;

/** "20", "+20", "-5" → what to add; `null` if it is no whole number, 0 or too much. */
export function parseAmount(s: string): number | null {
  const v = s.trim().replace("−", "-");
  if (!/^[+-]?\d{1,4}$/.test(v)) return null;
  const n = Number(v);
  return n === 0 || Math.abs(n) > MAX_ADD ? null : n;
}

/** The notes with a counter line after their last checklist line (else at the end). */
export function withCounter(notes: string, target: number, what: string): string {
  // Neither a line break nor a reminder of the line comes from the name.
  const label = what.replace(/⏰/g, "").replace(/\s+/g, " ").trim();
  const line = `- [0/${target}] ${label}`;
  if (!notes.trim()) return line;
  const lines = notes.split("\n");
  const last = lines.map((l) => /^ *[-*] \[[^\]]*\] /.test(l)).lastIndexOf(true);
  if (last < 0) return `${notes.trimEnd()}\n\n${line}`;
  lines.splice(last + 1, 0, line);
  return lines.join("\n");
}
