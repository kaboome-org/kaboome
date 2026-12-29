import { describe, expect, test } from "vitest";
import { readReminder, writeReminder } from "./reminder";

describe("reminder choices", () => {
  test("write one line and read it back", () => {
    for (const c of ["10m", "30m", "1d"] as const) expect(readReminder(writeReminder("Bring slides", c))).toBe(c);
    expect(writeReminder("Bring slides", "10m")).toBe("Bring slides\n⏰10m");
    expect(writeReminder("", "1d")).toBe("⏰1d");
  });

  test("replace each other and leave the text alone", () => {
    expect(writeReminder("Bring slides\n⏰10m", "30m")).toBe("Bring slides\n⏰30m");
    expect(writeReminder("Bring slides\n⏰10m", "none")).toBe("Bring slides");
    expect(writeReminder("⏰10m", "none")).toBe("");
  });

  test("reminders written by hand are not theirs", () => {
    for (const notes of ["Agenda ⏰15m", "⏰-1dT18:00", "⏰10m\n⏰30m"]) expect(readReminder(notes)).toBe("other");
    expect(writeReminder("Agenda ⏰15m\n⏰-1dT18:00", "10m")).toBe("Agenda ⏰15m\n⏰-1dT18:00\n⏰10m");
  });

  test("a reminder of a checklist line is about that line, not the event", () => {
    expect(readReminder("- [ ] Print ⏰30m")).toBe("none");
  });
});
