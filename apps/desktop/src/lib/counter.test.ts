import { describe, expect, it } from "vitest";
import { parseAmount, withCounter } from "./counter";

describe("counters", () => {
  it("reads whole amounts, also to take back", () => {
    expect(["20", " +20 ", "-5", "−5", "1000"].map(parseAmount)).toEqual([20, 20, -5, -5, 1000]);
    expect(["", "0", "7.5", "1001", "abc", "2h"].map(parseAmount)).toEqual([null, null, null, null, null, null]);
  });

  it("adds a line the core understands, and keeps the notes", () => {
    expect(withCounter("", 60, "Push-ups")).toBe("- [0/60] Push-ups");
    expect(withCounter("In the park\n", 5, " km \n run ")).toBe("In the park\n\n- [0/5] km run");
    expect(withCounter("- [ ] Shoes\nThen home", 5, "km ⏰90m")).toBe("- [ ] Shoes\n- [0/5] km 90m\nThen home");
  });
});
