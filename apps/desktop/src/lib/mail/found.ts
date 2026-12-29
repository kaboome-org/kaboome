import type { MailDraft, MailSource, MailStatus, ReviewItem } from "../api";

export const NAMES: Record<MailSource, string> = { gmail: "Gmail", outlook: "Outlook", imap: "IMAP" };

/** What the last action led to. */
export interface Message {
  text: string;
  bad: boolean;
}

/** A meeting link that needs a time, and every place it was found in. */
export interface Found {
  draft: MailDraft;
  sources: MailSource[];
}

/** The same invitation often reaches several mailboxes, and may be imported as a
 *  file too: one entry per link. What the file says comes first. */
export function foundLinks(fromFile: MailDraft[], inboxes: MailStatus[]): Found[] {
  const found = new Map<string, Found>();
  const add = (draft: MailDraft, source?: MailSource) => {
    const entry = found.get(draft.link) ?? { draft, sources: [] };
    if (source && !entry.sources.includes(source)) entry.sources.push(source);
    found.set(draft.link, entry);
  };
  for (const draft of fromFile) add(draft);
  for (const inbox of inboxes) for (const draft of inbox.drafts) add(draft, inbox.source);
  return [...found.values()];
}

/** The proposals from mails among everything that waits in the review
 *  (kaboome-google `invitations.rs`), for the count at the Mail tab. */
export const mailInvitations = (items: ReviewItem[]): ReviewItem[] => items.filter((i) => i.key.startsWith("invite-") && i.item_kind === "event");

/** Whether the header offers the review: always on the desktop; on a phone when more waits than
 *  the Mail tab already counts, such as what the assistant proposed. The review shows all of it. */
export const reviewButton = (desktop: boolean, pending: number, fromMail: number): boolean => desktop || pending > fromMail;
