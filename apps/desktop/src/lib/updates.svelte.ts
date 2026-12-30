// New versions of the app: what the hint, the banner and the settings show, and the way
// from "Download and install" over Android's permission to the installation.
// The work is done in Rust (updates.rs); nothing here depends on Android.
import { listen } from "@tauri-apps/api/event";
import { api, type UpdateStatus } from "./api";
import { versionUrl } from "./version";

export const updates = $state({
  status: null as UpdateStatus | null,
  /** An installation: percent loaded; 100 once Android has taken over. */
  percent: null as number | null,
  /** The dialog about "Install unknown apps" is open. */
  asking: false,
  /** The desktop's dialog with the release notes is open. */
  reading: false,
  /** Android has not installed it: the user said no, or a protection blocked it. */
  refused: null as "cancelled" | "blocked" | null,
  error: "",
});

/** Follows the background check and the download. Returns how to stop. */
export function watchUpdates(): () => void {
  const stop = [
    listen<UpdateStatus>("update", (e) => (updates.status = e.payload)),
    listen<number>("update-progress", (e) => {
      if (updates.percent !== null) updates.percent = e.payload;
    }),
  ];
  return () => stop.forEach((s) => void s.then((f) => f()));
}

/** Only the latest attempt may change what is shown. */
let attempt = 0;

export async function installUpdate(version: string) {
  const mine = ++attempt;
  updates.percent = 0;
  updates.error = "";
  updates.refused = null;
  updates.asking = false;
  try {
    const result = await api.updateInstall(version);
    if (mine !== attempt) return;
    if (result === "permission") updates.asking = true;
    else if (result !== "done") updates.refused = result;
  } catch (e) {
    if (mine === attempt) updates.error = String(e);
  } finally {
    if (mine === attempt) updates.percent = null;
  }
}

let resuming = false;

/**
 * At the start and whenever the app comes to the front: the current state, and
 * an installation that waited for the permission goes on. The wait is kept in
 * Rust, because Android may restart the app when the user grants it.
 */
export async function resumeUpdate() {
  if (resuming || updates.percent !== null) return;
  resuming = true;
  try {
    const status = await api.updateStatus();
    updates.status = status;
    if (status.waiting && status.offer && (await api.updateAllowed())) void installUpdate(status.offer.version);
  } catch {
    // Not essential: tried again the next time.
  } finally {
    resuming = false;
  }
}

/** "Later" or "Skip this version". */
export async function dismissUpdate(version: string, skip: boolean) {
  updates.error = "";
  updates.refused = null;
  try {
    updates.status = await api.updateDismiss(version, skip);
    updates.reading = false;
  } catch (e) {
    updates.error = String(e);
  }
}

/** The hint beside the version was clicked: the banner on Android, the page on iOS, the notes on the desktop. */
export async function openHint(openPage: (url: string) => void) {
  const { way, newer } = updates.status ?? {};
  if (!newer) return;
  if (way === "install") updates.status = await api.updateShow();
  else if (way === "page") openPage(versionUrl({ version: newer.version, commit: "" }));
  else {
    updates.error = "";
    updates.reading = true;
  }
}

export async function cancelPermission() {
  updates.asking = false;
  await api.updateCancel().catch(() => {});
}

export async function openInstallSettings() {
  try {
    await api.updateSettings();
  } catch (e) {
    updates.asking = false;
    updates.error = String(e);
  }
}

/** Release notes (Markdown) as plain text: they are foreign text and never become HTML. */
export function plainNotes(markdown: string): string {
  return markdown
    .replace(/\r\n?/g, "\n")
    .replace(/^#{1,6}\s+/gm, "")
    .replace(/^(\s*)[-*]\s+/gm, "$1• ")
    .replace(/^>\s?/gm, "")
    .replace(/\[([^\]\n]+)\]\([^)\n]*\)/g, "$1")
    .replace(/\*\*([^*\n]+)\*\*/g, "$1")
    .replace(/`([^`\n]+)`/g, "$1")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}
