// The colour scheme: follows the system until the user chooses one here.
import { beforeEach, describe, expect, test, vi } from "vitest";

let listener: ((e: { matches: boolean }) => void) | null;
let attributes: Record<string, string>;

/** Loads the module as a fresh start of the app would. */
async function start(systemDark: boolean) {
  vi.resetModules();
  listener = null;
  attributes = {};
  vi.stubGlobal("window", {
    matchMedia: () => ({ matches: systemDark, addEventListener: (_: string, f: typeof listener) => (listener = f) }),
  });
  vi.stubGlobal("document", {
    documentElement: { setAttribute: (k: string, v: string) => (attributes[k] = v) },
  });
  const { startTheme, theme } = await import("./theme.svelte");
  startTheme();
  return theme;
}

beforeEach(() => localStorage.clear());

describe("theme", () => {
  test("follows the system, also when it changes while the app runs", async () => {
    const theme = await start(true);
    expect([theme.choice, theme.shown, attributes["data-theme"]]).toEqual(["system", "dark", "dark"]);
    listener!({ matches: false });
    expect([theme.shown, attributes["data-theme"]]).toEqual(["light", "light"]);
  });

  test("a choice wins over the system and is remembered", async () => {
    (await start(false)).set("dark");
    expect(attributes["data-theme"]).toBe("dark");
    const again = await start(false);
    expect([again.choice, again.shown]).toEqual(["dark", "dark"]);
    listener!({ matches: false });
    expect(attributes["data-theme"]).toBe("dark");
  });

  test("an unknown stored value counts as no choice", async () => {
    localStorage.setItem("kaboome.theme", "purple");
    expect((await start(false)).choice).toBe("system");
  });
});
