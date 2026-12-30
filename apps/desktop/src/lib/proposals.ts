// The card under an answer of the assistant: which of its proposals are still open.
import type { Proposal, ReviewItem } from "./api";

export type Outcome = "approved" | "rejected";

export type Row =
  /** Waits for a decision. `foreign`: somebody else may have written part of it. "edited" after
   *  the answer, or "waited" on the same item before it. */
  | { state: "open"; key: string; item: ReviewItem; foreign: "edited" | "waited" | null }
  /** Decided here, or no longer open for another reason. */
  | { state: Outcome | "gone"; key: string; title: string };

/** What the card of one answer gets. `mixed`: it took in a change that was not from this chat. */
export type Own = Proposal & { mixed?: boolean };

/** `seen`: titles of the rows shown so far; `outcomes`: what was decided in this card.
 *  Proposals of a chat opened later that are no longer open have no title and are left out. */
export function rowsOf(proposed: Own[], pending: ReviewItem[], outcomes: Record<string, Outcome>, seen: Record<string, string>): Row[] {
  return proposed.flatMap((p): Row[] => {
    const done = outcomes[p.key];
    if (done) return [{ state: done, key: p.key, title: seen[p.key] ?? "" }];
    const item = pending.find((i) => i.key === p.key);
    if (item) return [{ state: "open", key: p.key, item, foreign: item.stamp !== p.stamp ? "edited" : p.mixed ? "waited" : null }];
    return p.key in seen ? [{ state: "gone", key: p.key, title: seen[p.key] }] : [];
  });
}

/** Whether anything of the change can be seen. */
export const visible = (item: ReviewItem) => item.change !== "modified" || item.fields.length > 0;

/** What "Approve all" and "Discard all" take: only what the answer proposed, as it proposed it,
 *  and nothing that cannot be shown. */
export function decidable(rows: Row[]): { approve: ReviewItem[]; reject: ReviewItem[] } {
  const own = rows.flatMap((r) => (r.state === "open" && !r.foreign && visible(r.item) ? [r.item] : []));
  return { approve: own.filter((i) => i.change !== "invalid"), reject: own };
}

/** For each answer its proposals, without those a later answer changed again: they are shown
 *  there. A change that waited before is fine if an earlier answer of this chat made it. */
export function latest(answers: (Proposal[] | undefined)[]): Own[][] {
  const clean = new Set<string>();
  const all = answers.map((a) =>
    (a ?? []).map((p): Own => {
      const mixed = !!p.waited && !clean.has(`${p.key} ${p.waited}`);
      if (!mixed) clean.add(`${p.key} ${p.stamp}`);
      return { ...p, mixed };
    }),
  );
  return all.map((mine, i) => mine.filter((p) => !all.slice(i + 1).some((later) => later.some((l) => l.key === p.key))));
}

const SHOWN_FIELDS = 5;

/** The lines of a row. A new or deleted item starts with its kind and title, which the row
 *  shows already. `more`: how many are only in the review. */
export function details(item: ReviewItem): { fields: ReviewItem["fields"]; more: number } {
  const all = item.change === "modified" ? item.fields : item.fields.slice(1).filter((f) => (f.after || f.before) !== item.title);
  return { fields: all.slice(0, SHOWN_FIELDS), more: Math.max(0, all.length - SHOWN_FIELDS) };
}
