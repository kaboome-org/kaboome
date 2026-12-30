import { render } from "svelte/server";
import { describe, expect, it } from "vitest";
import type { ReviewItem } from "./api";
import ProposalCard from "./ProposalCard.svelte";
import { decidable, details, latest, rowsOf } from "./proposals";

const change = (key: string, more: Partial<ReviewItem> = {}): ReviewItem => ({
  key,
  stamp: `${key}-1`,
  change: "added",
  item_kind: "task",
  title: `Title ${key}`,
  fields: [],
  error: null,
  exposes_plaintext: false,
  moves_fixed: false,
  gone: null,
  native: null,
  suggested_by: null,
  time_before: null,
  time_after: null,
  ...more,
});
const shown = (...keys: string[]) => keys.map((key) => ({ key, stamp: `${key}-1` }));

describe("rows", () => {
  it("are the proposals of the answer, not what else waits", () => {
    const rows = rowsOf(shown("a"), [change("a"), change("script")], {}, {});
    expect(rows.map((r) => r.key)).toEqual(["a"]);
    expect(decidable(rows).approve.map((i) => i.key)).toEqual(["a"]);
  });

  it("mark what was edited since, and leave it out of 'all'", () => {
    const rows = rowsOf(shown("a", "b"), [change("a"), change("b", { stamp: "other" })], {}, {});
    expect(rows.map((r) => r.state === "open" && r.foreign)).toEqual([null, "edited"]);
    expect(decidable(rows).approve.map((i) => i.key)).toEqual(["a"]);
    expect(decidable(rows).reject.map((i) => i.key)).toEqual(["a"]);
  });

  it("never offer an invalid file for approval", () => {
    const rows = rowsOf(shown("a"), [change("a", { change: "invalid" })], {}, {});
    expect(decidable(rows)).toMatchObject({ approve: [], reject: [{ key: "a" }] });
  });

  it("follow what is decided here and elsewhere", () => {
    const seen = { a: "A", b: "B" };
    expect(rowsOf(shown("a", "b"), [], { a: "approved" }, seen)).toEqual([
      { state: "approved", key: "a", title: "A" },
      { state: "gone", key: "b", title: "B" },
    ]);
    // Decided stays decided: a later change of the same item is not from this answer.
    expect(rowsOf(shown("a"), [change("a", { stamp: "later" })], { a: "rejected" }, seen)[0].state).toBe("rejected");
    // A chat opened later knows no titles.
    expect(rowsOf(shown("a"), [], {}, {})).toEqual([]);
  });
});

describe("answers", () => {
  it("leave a proposal to the last answer that changed it", () => {
    expect(latest([shown("a", "b"), undefined, shown("b", "c")]).map((l) => l.map((p) => p.key))).toEqual([["a"], [], ["b", "c"]]);
  });
});

describe("changes that waited before the answer", () => {
  const p = (key: string, stamp: string, waited?: string) => ({ key, stamp, waited });
  it("are marked and left out of 'all'", () => {
    const [own] = latest([[p("a", "a-1", "script"), p("b", "b-1")]]);
    const rows = rowsOf(own, [change("a"), change("b")], {}, {});
    expect(rows.map((r) => r.state === "open" && r.foreign)).toEqual(["waited", null]);
    expect(decidable(rows).approve.map((i) => i.key)).toEqual(["b"]);
    expect(decidable(rows).reject.map((i) => i.key)).toEqual(["b"]);
  });

  it("are fine from an earlier answer, unless that one took in a foreign one", () => {
    const last = (...answers: ReturnType<typeof p>[][]) => latest(answers).at(-1)![0].mixed;
    expect(last([p("a", "1")], [p("a", "2", "1")])).toBe(false);
    expect(last([p("a", "1", "script")], [p("a", "2", "1")])).toBe(true);
    // Edited between the two answers.
    expect(last([p("a", "1")], [p("a", "2", "script")])).toBe(true);
    // The same stamp on another item says nothing.
    expect(last([p("b", "1")], [p("a", "2", "1")])).toBe(true);
  });
});

describe("a change that cannot be shown", () => {
  it("says so and is not part of 'all'", () => {
    const rows = rowsOf(shown("a"), [change("a", { change: "modified", fields: [] })], {}, {});
    expect(decidable(rows)).toEqual({ approve: [], reject: [] });
  });
});

describe("details", () => {
  const f = (label: string, after: string) => ({ label, before: "", after });
  it("skip what the row shows already and say how many are left out", () => {
    const item = change("a", { title: "Trip", fields: [f("Type", "Task"), f("Title", "Trip"), ...["1", "2", "3", "4", "5", "6"].map((x) => f(x, x))] });
    expect(details(item)).toMatchObject({ fields: [{ label: "1" }, { label: "2" }, { label: "3" }, { label: "4" }, { label: "5" }], more: 1 });
    expect(details({ ...item, change: "modified", fields: [f("Title", "Trip")] }).fields).toHaveLength(1);
  });
});

describe("card", () => {
  const card = (pending: ReviewItem[], proposed = shown("a")) =>
    render(ProposalCard, { props: { proposed, pending, onApprove: async () => true, onReject: async () => true, onReview: () => {} } }).body;

  it("shows every warning of the review", () => {
    const out = card([change("a", { exposes_plaintext: true, moves_fixed: true, native: "decline", suggested_by: "Kim", error: "Broken" })]);
    for (const text of ["plain text", "time is fixed", "invitation will be declined", "Suggested by Kim", "Broken"]) expect(out).toContain(text);
  });

  it("says that approving brings back what was deleted elsewhere", () => {
    const back = { change: "modified", gone: "returns" } as const;
    expect(card([change("a", { ...back, item_kind: "event" })])).toContain("Approving brings it back, encrypted");
    expect(card([change("a", back)])).toContain("Approving brings it back. To keep it deleted");
    expect(card([change("a", { change: "modified" })])).not.toContain("brings it back");
    const native = card([change("a", { change: "modified", item_kind: "event", gone: "stays" })]);
    expect(native).toContain("Kaboome cannot bring it back there");
    expect(native).not.toContain("Approving");
  });

  it("says when nothing of the change can be seen", () => {
    expect(card([change("a", { change: "modified" })])).toContain("cannot be shown here");
    expect(card([change("a")])).not.toContain("cannot be shown here");
  });

  it("keeps foreign text as text", () => {
    const evil = '<img src=x onerror="alert(1)"> **bold** [x](https://evil.example)';
    const out = card([change("a", { title: evil, fields: [{ label: "Type", before: "", after: "Task" }, { label: "Notes", before: "", after: evil }] })]);
    expect(out).not.toMatch(/<img|<strong[^>]*>bold|role="link"|href/);
    expect(out).toContain("**bold** [x](https://evil.example)");
  });

  it("has nothing to click without something open, and does not take the focus", () => {
    expect(card([])).not.toContain("<button");
    expect(card([change("a")])).not.toContain("autofocus");
  });
});
