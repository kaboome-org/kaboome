// UI language. English is the default and the fallback for missing German keys.
// Strings live in `en.ts` / `de.ts`; `t()` is reactive (reads the current locale).
import { invoke } from "@tauri-apps/api/core";
import { de } from "./de";
import { en, type Key } from "./en";

export type Locale = "en" | "de";

export const LOCALES: { id: Locale; label: string }[] = [
  { id: "en", label: "English" },
  { id: "de", label: "Deutsch" },
];

const DICTS: Record<Locale, Partial<Record<Key, string>>> = { en, de };
/** BCP 47 tags for dates and numbers: 24 h clock, Monday-first in both. */
const INTL: Record<Locale, string> = { en: "en-GB", de: "de-DE" };
const STORAGE = "kaboome.locale";

function load(): Locale {
  try {
    const saved = localStorage.getItem(STORAGE);
    if (saved === "en" || saved === "de") return saved;
  } catch {
    /* no storage: default */
  }
  return "en";
}

let current = $state<Locale>(load());
document.documentElement.lang = current;
tellCore(current);

/** Messages from the Rust core (errors, review labels) follow the UI language. */
function tellCore(l: Locale) {
  invoke("set_locale", { locale: l }).catch(() => {
    /* outside the app (tests): nothing to tell */
  });
}

export const i18n = {
  get locale(): Locale {
    return current;
  },
  /** For `Intl` formatters. */
  get intl(): string {
    return INTL[current];
  },
  set(l: Locale) {
    current = l;
    document.documentElement.lang = l;
    tellCore(l);
    try {
      localStorage.setItem(STORAGE, l);
    } catch {
      /* per device convenience only */
    }
  },
};

/** `t("synced", { parts })` → the text with `{parts}` filled in. */
export function t(key: Key, params: Record<string, string | number> = {}): string {
  const text = DICTS[current][key] ?? en[key];
  return text.replace(/\{(\w+)\}/g, (m, name: string) => (name in params ? String(params[name]) : m));
}

/** Counted text: uses `<key>_one` for 1, `<key>_other` otherwise; `{n}` is the count. */
export function tn(key: string, n: number, params: Record<string, string | number> = {}): string {
  return t(`${key}_${n === 1 ? "one" : "other"}` as Key, { n, ...params });
}
