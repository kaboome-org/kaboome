import { i18n } from "./i18n/index.svelte";

/** Bytes as gigabytes with one digit, as stores show it: 2481831936 → "2.5". */
export function gigabytes(bytes: number): string {
  return new Intl.NumberFormat(i18n.locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 }).format(bytes / 1e9);
}
