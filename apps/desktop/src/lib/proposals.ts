// The card under an answer of the assistant: which of its proposals are still open.
import type { ReviewItem, Shown } from "./api";

export type Outcome = "approved" | "rejected";

export type Row =
  /** Waits for a decision. `edited`: not as the answer proposed it, so somebody else may have written it. */
  | { state: "open"; key: string; item: ReviewItem; edited: boolean }
  /** Decided here, or no longer open for another reason. */
  | { state: Outcome | "gone"; key: string; title: string };

/** `seen`: titles of the rows shown so far; `outcomes`: what was decided in this card.
 *  Proposals of a chat opened later that are no longer open have no title and are left out. */
export function rowsOf(proposed: Shown[], pending: ReviewItem[], outcomes: Record<string, Outcome>, seen: Record<string, string>): Row[] {
  return proposed.flatMap((p): Row[] => {
    const done = outcomes[p.key];
    if (done) return [{ state: done, key: p.key, title: seen[p.key] ?? "" }];
    const item = pending.find((i) => i.key === p.key);
    if (item) return [{ state: "open", key: p.key, item, edited: item.stamp !== p.stamp }];
    return p.key in seen ? [{ state: "gone", key: p.key, title: seen[p.key] }] : [];
  });
}

/** What "Approve all" and "Discard all" take: only what the answer proposed, as it proposed it. */
export function decidable(rows: Row[]): { approve: ReviewItem[]; reject: ReviewItem[] } {
  const own = rows.flatMap((r) => (r.state === "open" && !r.edited ? [r.item] : []));
  return { approve: own.filter((i) => i.change !== "invalid"), reject: own };
}

/** For each answer its proposals without those a later answer changed again: they are shown there. */
export function latest(answers: (Shown[] | undefined)[]): Shown[][] {
  const later = new Set<string>();
  const out: Shown[][] = [];
  for (let i = answers.length - 1; i >= 0; i--) {
    const mine = (answers[i] ?? []).filter((p) => !later.has(p.key));
    for (const p of mine) later.add(p.key);
    out[i] = mine;
  }
  return out;
}

const SHOWN_FIELDS = 5;

/** The lines of a row. A new or deleted item starts with its kind and title, which the row
 *  shows already. `more`: how many are only in the review. */
export function details(item: ReviewItem): { fields: ReviewItem["fields"]; more: number } {
  const all = item.change === "modified" ? item.fields : item.fields.slice(1).filter((f) => (f.after || f.before) !== item.title);
  return { fields: all.slice(0, SHOWN_FIELDS), more: Math.max(0, all.length - SHOWN_FIELDS) };
}
