import { describe, expect, it } from "vitest";
import { jsonAccept } from "./files";

describe("jsonAccept", () => {
  it("does not filter on Android, where downloaded JSON often has another MIME type", () => {
    expect(jsonAccept("Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 Chrome/131.0 Mobile Safari/537.36")).toBeUndefined();
  });

  it("filters for JSON elsewhere", () => {
    expect(jsonAccept("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko)")).toBe(".json,application/json");
    expect(jsonAccept("Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15")).toBe(".json,application/json");
  });
});
