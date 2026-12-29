// Day and time in typed text, in both languages.
import { describe, expect, test } from "vitest";
import { recognize } from "./recognize";
import source from "./recognize.ts?raw";

// Wednesday, 10 March 2027, 13:20.
const now = new Date(2027, 2, 10, 13, 20);
const pad = (n: number) => String(n).padStart(2, "0");
const hm = (m: number | null) => (m === null ? "" : `${pad(Math.floor(m / 60))}:${pad(m % 60)}`);
/** "title | day.month. | start-end" */
function read(text: string): string | null {
  const r = recognize(text, now);
  return r && `${r.title} | ${r.day ? `${r.day.getDate()}.${r.day.getMonth() + 1}.` : ""} | ${hm(r.start)}${r.end === null ? "" : `-${hm(r.end)}`}`;
}

describe("recognize", () => {
  test.each([
    ["Kaffee morgen 11 Uhr", "Kaffee | 11.3. | 11:00"],
    ["Zahnarzt am Freitag um 14:30", "Zahnarzt | 12.3. | 14:30"],
    ["Übermorgen 9.15 Uhr Werkstatt", "Werkstatt | 12.3. | 09:15"],
    ["Elternabend 24.3. 19 Uhr", "Elternabend | 24.3. | 19:00"],
    ["Urlaub planen 3. Mai", "Urlaub planen | 3.5. | "],
    ["Workshop nächsten Montag von 14 bis 16 Uhr", "Workshop | 15.3. | 14:00-16:00"],
    ["Yoga heute Abend 20 Uhr 15", "Yoga | 10.3. | 20:15"],
    ["Bericht in 2 Wochen", "Bericht | 24.3. | "],
    ["Coffee tomorrow 11am", "Coffee | 11.3. | 11:00"],
    ["Dentist on Friday at 2:30 pm", "Dentist | 12.3. | 14:30"],
    ["Lunch at noon", "Lunch |  | 12:00"],
    ["Call at 9", "Call |  | 09:00"],
    ["Review March 24 2-4pm", "Review | 24.3. | 14:00-16:00"],
    ["Flight 5th of May 2028 6:05", "Flight | 5.5. | 06:05"],
    ["Party Saturday 22:00-02:00", "Party | 13.3. | 22:00-26:00"],
    ["Brunch 11-1pm", "Brunch |  | 11:00-13:00"],
    ["Walk 2027-04-01", "Walk | 1.4. | "],
  ])("%s", (text, expected) => expect(read(text)).toBe(expected));

  test("“heute Morgen” is today, a bare “morgen” is tomorrow", () => {
    expect(read("Lauf heute morgen 7 Uhr")).toBe("Lauf | 10.3. | 07:00");
    expect(read("Lauf morgen 7 Uhr")).toBe("Lauf | 11.3. | 07:00");
  });

  test("leaves no brackets, signs or small words behind", () => {
    expect(read("Call (tomorrow) mum")).toBe("Call mum | 11.3. | ");
    expect(read("Call (mum tomorrow)")).toBe("Call (mum) | 11.3. | ");
    expect(read("Lunch, on Friday at 12:30")).toBe("Lunch | 12.3. | 12:30");
    expect(read("on Friday")).toBe(" | 12.3. | ");
  });

  test("uses no lookbehind, which Safari 16.0 does not know", () => {
    expect(source).not.toMatch(/\(\?<[=!]/);
  });

  test("a weekday is always the coming one, also today's", () => {
    expect(read("Chor Mittwoch")).toBe("Chor | 17.3. | ");
  });

  test("a day already over this year is next year's", () => {
    expect(recognize("Party 1.2.", now)?.day).toEqual(new Date(2028, 1, 1));
    expect(recognize("Party 10 March", now)?.day).toEqual(new Date(2027, 2, 10));
  });

  test.each(["Room 12 cleaning", "Buy 3 apples", "Guten Morgenkaffee", "Maybe later", "Version 2.1 testen", "Marching band", "", "Konzept"])(
    "leaves “%s” alone",
    (text) => expect(recognize(text, now)).toBeNull(),
  );

  test("days and times that do not exist are not offered", () => {
    expect(recognize("Treffen 31.2.", now)).toBeNull();
    expect(recognize("Treffen 27:00", now)).toBeNull();
    expect(recognize("Meet 14pm", now)).toBeNull();
  });
});
