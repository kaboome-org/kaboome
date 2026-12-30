import { beforeEach, describe, expect, test, vi } from "vitest";

const calls = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: calls.invoke }));

import { cancelPermission, dismissUpdate, installUpdate, openHint, plainNotes, resumeUpdate, updates } from "./updates.svelte";

const status = (waiting: boolean) => ({
  way: "install" as "install" | "page" | "notes",
  enabled: true,
  current: "0.1.0",
  checked: null,
  newer: { version: "0.2.0", notes: "", size: 1 },
  offer: { version: "0.2.0", notes: "", size: 1 },
  waiting,
});

/** Answers the Rust commands; counts the installations. */
function backend(answers: Record<string, unknown>) {
  calls.invoke.mockReset();
  calls.invoke.mockImplementation(async (cmd: string) => {
    const a = answers[cmd];
    if (a instanceof Error) throw a.message;
    return a;
  });
}
const installs = () => calls.invoke.mock.calls.filter(([c]) => c === "update_install").length;

beforeEach(() => {
  Object.assign(updates, { status: null, percent: null, asking: false, refused: null, reading: false, error: "" });
});

describe("installing an update", () => {
  test("asks for the permission if Android does not allow it yet", async () => {
    backend({ update_install: "permission" });
    await installUpdate("0.2.0");
    expect(updates).toMatchObject({ asking: true, percent: null, error: "" });
  });

  test("goes on by itself when the user comes back with the permission, only once", async () => {
    backend({ update_status: status(true), update_allowed: true, update_install: "done" });
    updates.asking = true;
    // Focus and visibility change arrive together.
    await Promise.all([resumeUpdate(), resumeUpdate()]);
    expect(installs()).toBe(1);
    expect(updates.asking).toBe(false);
  });

  test("keeps the dialog when the user comes back without the permission", async () => {
    backend({ update_status: status(true), update_allowed: false });
    updates.asking = true;
    await resumeUpdate();
    expect(installs()).toBe(0);
    expect(updates.asking).toBe(true);
  });

  test("never starts by itself without having been asked for", async () => {
    backend({ update_status: status(false), update_allowed: true });
    await resumeUpdate();
    expect(installs()).toBe(0);
    expect(updates.status?.offer?.version).toBe("0.2.0");
  });

  test("shows why it was refused", async () => {
    backend({ update_install: new Error("another key") });
    await installUpdate("0.2.0");
    expect(updates).toMatchObject({ error: "another key", percent: null });
  });

  test.each(["blocked", "cancelled"] as const)("does not stay silent when Android answers %s, until the next attempt", async (answer) => {
    backend({ update_install: answer });
    await installUpdate("0.2.0");
    expect(updates).toMatchObject({ refused: answer, percent: null, error: "" });
    backend({ update_install: "done" });
    await installUpdate("0.2.0");
    expect(updates.refused).toBe(null);
  });

  test("an older attempt does not disturb the current one", async () => {
    backend({});
    let first = (_: string) => {};
    calls.invoke.mockImplementationOnce(() => new Promise((r) => (first = r)));
    calls.invoke.mockImplementationOnce(() => new Promise(() => {}));
    const old = installUpdate("0.2.0");
    void installUpdate("0.2.0");
    first("permission");
    await old;
    expect(updates).toMatchObject({ asking: false, percent: 0 });
  });

  test("cancelling the dialog ends the wait", async () => {
    backend({ update_cancel: null });
    updates.asking = true;
    await cancelPermission();
    expect(updates.asking).toBe(false);
    expect(calls.invoke).toHaveBeenCalledWith("update_cancel");
  });
});

describe("the hint beside the version", () => {
  const page = vi.fn();
  const known = (way: "install" | "page" | "notes") => {
    page.mockReset();
    updates.status = { ...status(false), way, offer: null };
  };

  test("brings the banner back on Android after Later", async () => {
    known("install");
    backend({ update_show: status(false) });
    await openHint(page);
    expect(updates.status?.offer?.version).toBe("0.2.0");
    expect(updates.reading).toBe(false);
    expect(page).not.toHaveBeenCalled();
  });

  test("opens the page of the version on iOS", async () => {
    known("page");
    await openHint(page);
    expect(page).toHaveBeenCalledWith("https://github.com/kaboome-org/kaboome/releases/tag/v0.2.0");
  });

  test("shows the notes on the desktop; skipping closes them", async () => {
    known("notes");
    await openHint(page);
    expect(updates.reading).toBe(true);
    expect(page).not.toHaveBeenCalled();
    backend({ update_dismiss: new Error("disk full") });
    await dismissUpdate("0.2.0", true);
    expect(updates).toMatchObject({ reading: true, error: "disk full" });
    backend({ update_dismiss: { ...status(false), newer: null, offer: null } });
    await dismissUpdate("0.2.0", true);
    expect(calls.invoke).toHaveBeenCalledWith("update_dismiss", { version: "0.2.0", skip: true });
    expect(updates).toMatchObject({ reading: false, status: { newer: null } });
  });
});

describe("release notes", () => {
  test("become plain text", () => {
    expect(plainNotes("### Added\r\n\r\n**Planning**\r\n- A `kb` [link](https://example.org) (#1)\n\n\n\n> Note")).toBe(
      "Added\n\nPlanning\n• A kb link (#1)\n\nNote",
    );
  });
});
