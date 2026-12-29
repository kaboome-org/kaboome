// The reminder choices of the event editor. A reminder is a `⏰` at the end of a
// line in the notes (kaboome-core `checklist::note_reminders`); the choices use a
// line of its own, so text and reminders written by hand stay as they are.
export const REMINDERS = ["10m", "30m", "1d"] as const;
export type ReminderChoice = "none" | (typeof REMINDERS)[number] | "other";

const OWN_LINE = /^\s*⏰(10m|30m|1d)\s*$/;
const isList = (line: string) => /^\s*[-*]\s+\[/.test(line);

/** "other": reminders the choices cannot show, or several. */
export function readReminder(notes: string): ReminderChoice {
  const lines = notes.split("\n").filter((l) => !isList(l) && /(?:^|\s)⏰\S+\s*$/.test(l));
  if (!lines.length) return "none";
  const own = lines[0].match(OWN_LINE);
  return lines.length === 1 && own ? (own[1] as ReminderChoice) : "other";
}

/** Replaces the line the choices wrote; everything else in the notes stays. */
export function writeReminder(notes: string, choice: Exclude<ReminderChoice, "other">): string {
  const rest = notes.split("\n").filter((l) => !OWN_LINE.test(l)).join("\n").replace(/\n+$/, "");
  if (choice === "none") return rest;
  return `${rest}${rest ? "\n" : ""}⏰${choice}`;
}
