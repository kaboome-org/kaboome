// Test environment: the few browser globals the modules touch at import time,
// without a full DOM. Tauri is not there, so `invoke` is a stub.
import { vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.reject(new Error("no Tauri in tests"))),
}));

/** In-memory `Storage`, emptied before each test. */
class MemoryStorage {
  private items = new Map<string, string>();
  get length() {
    return this.items.size;
  }
  key(i: number) {
    return [...this.items.keys()][i] ?? null;
  }
  getItem(k: string) {
    return this.items.get(k) ?? null;
  }
  setItem(k: string, v: string) {
    this.items.set(k, String(v));
  }
  removeItem(k: string) {
    this.items.delete(k);
  }
  clear() {
    this.items.clear();
  }
}

const g = globalThis as Record<string, unknown>;
Object.defineProperty(globalThis, "localStorage", { value: new MemoryStorage(), configurable: true, writable: true });
g.document ??= { documentElement: { lang: "" } };
/** Narrow screens are simulated by setting `globalThis.__narrow`. */
g.window ??= {
  matchMedia: (query: string) => ({ matches: query.includes("max-width") && g.__narrow === true, media: query }),
};
