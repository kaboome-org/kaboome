import { beforeEach, describe, expect, test } from "vitest";
import { loadPanel, savePanel } from "./panel";

beforeEach(() => localStorage.clear());
const old = (p: object) => localStorage.setItem("kaboome.panels", JSON.stringify(p));

describe("loadPanel", () => {
  test("starts with the task list beside the calendar", () => {
    expect(loadPanel()).toEqual({ open: true, tab: "tasks", wide: false });
  });

  test("comes back as it was left", () => {
    savePanel({ open: false, tab: "chat", wide: true });
    expect(loadPanel()).toEqual({ open: false, tab: "chat", wide: true });
  });

  test("takes over the three panels of version 0.1", () => {
    old({ tasks: false, calendar: true, chat: true });
    expect(loadPanel()).toEqual({ open: true, tab: "chat", wide: false });
    old({ tasks: true, calendar: false, chat: false });
    expect(loadPanel()).toEqual({ open: true, tab: "tasks", wide: true });
    old({ tasks: false, calendar: true, chat: false });
    expect(loadPanel()).toEqual({ open: false, tab: "tasks", wide: false });
  });

  test("survives a damaged value", () => {
    localStorage.setItem("kaboome.panel", "{oops");
    old({});
    expect(loadPanel().open).toBe(true);
  });
});
