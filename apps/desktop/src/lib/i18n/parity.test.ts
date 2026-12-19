// German and English must offer the same strings with the same placeholders,
// so a translation never drops or invents a `{name}` that `t()` fills in.
import { describe, expect, test } from "vitest";
import { de } from "./de";
import { en } from "./en";
import { i18n, t, tn } from "./index.svelte";

const enDict: Record<string, string> = en;
const deDict: Record<string, string | undefined> = de;

/** The `{placeholders}` of a text, sorted and without duplicates. */
const placeholders = (text: string) => [...new Set([...text.matchAll(/\{(\w+)\}/g)].map((m) => m[1]))].sort();

describe("German and English strings", () => {
  test("have the same keys", () => {
    const missing = Object.keys(en).filter((k) => !(k in de));
    const extra = Object.keys(de).filter((k) => !(k in en));
    expect({ missing, extra }).toEqual({ missing: [], extra: [] });
  });

  test("use the same placeholders", () => {
    const differ = Object.keys(en)
      .filter((k) => deDict[k] !== undefined)
      .filter((k) => placeholders(enDict[k]).join() !== placeholders(deDict[k]!).join())
      .map((k) => `${k}: en {${placeholders(enDict[k])}} de {${placeholders(deDict[k]!)}}`);
    expect(differ).toEqual([]);
  });

  test("are not empty", () => {
    const empty = [...Object.entries(enDict), ...Object.entries(deDict)].filter(([, v]) => !v?.trim()).map(([k]) => k);
    expect(empty).toEqual([]);
  });

  test("come in complete _one / _other pairs for counted texts", () => {
    const keys = Object.keys(en);
    const broken = keys
      .filter((k) => /_(one|other)$/.test(k))
      .filter((k) => !keys.includes(k.replace(/_one$/, "_other")) || !keys.includes(k.replace(/_other$/, "_one")));
    expect(broken).toEqual([]);
  });

  test("have no half-written placeholders like {name or name}", () => {
    // Literal braces (a JSON example) are fine; a brace touching a word without its partner is not.
    const unbalanced = [...Object.entries(enDict), ...Object.entries(deDict)]
      .filter(([, v]) => /\{\w+(?![\w}])/.test(v!) || /(?<!\{\w*)\w\}/.test(v!))
      .map(([k, v]) => `${k}: ${v}`);
    expect(unbalanced).toEqual([]);
  });
});

describe("t and tn", () => {
  test("fill in placeholders and keep unknown ones", () => {
    i18n.set("en");
    expect(t("header.prevDays", { n: 3 })).toBe("3 days back");
    expect(t("header.prevDays")).toBe("{n} days back");
  });

  test("pick the singular only for exactly one", () => {
    i18n.set("en");
    expect(tn("header.unsynced", 1)).toBe("1 change not yet synced");
    expect(tn("header.unsynced", 0)).toBe("0 changes not yet synced");
    expect(tn("header.unsynced", 2)).toBe("2 changes not yet synced");
  });

  test("follow the chosen language", () => {
    i18n.set("de");
    expect(i18n.intl).toBe("de-DE");
    expect(t("common.cancel")).toBe("Abbrechen");
    i18n.set("en");
    expect(i18n.intl).toBe("en-GB");
    expect(t("common.cancel")).toBe("Cancel");
  });
});
