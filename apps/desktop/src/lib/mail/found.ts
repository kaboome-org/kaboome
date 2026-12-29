import type { MailDraft, MailSource, MailStatus } from "../api";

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
