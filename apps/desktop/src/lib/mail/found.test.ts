import { expect, test } from "vitest";
import type { ReviewItem } from "../api";
import { foundLinks, mailInvitations, reviewButton } from "./found";

const draft = (link: string, title = link) => ({ title, link, details: "" });

test("a link found in several places is one entry that knows them all", () => {
  const found = foundLinks(
    [draft("https://meet.example/a", "From the file"), draft("https://meet.example/a")],
    [
      { source: "gmail", drafts: [draft("https://meet.example/a"), draft("https://meet.example/b")] },
      { source: "imap", drafts: [draft("https://meet.example/b"), draft("https://meet.example/a")] },
    ],
  );
  expect(found.map((f) => [f.draft.link, f.draft.title, f.sources])).toEqual([
    ["https://meet.example/a", "From the file", ["gmail", "imap"]],
    ["https://meet.example/b", "https://meet.example/b", ["gmail", "imap"]],
  ]);
});

test("a link only in the file has no mailbox to remove it from", () => {
  expect(foundLinks([draft("x")], [])).toEqual([{ draft: draft("x"), sources: [] }]);
});

test("the phone reviews invitations from mails, not other changes in the folder", () => {
  const item = (key: string, item_kind: string) => ({ key, item_kind }) as ReviewItem;
  const items = [item("invite-1", "event"), item("report", "task"), item("lunch", "event"), item("invite-2", "task")];
  expect(mailInvitations(items).map((i) => i.key)).toEqual(["invite-1"]);
});

test("a phone offers the review as soon as something besides mail waits", () => {
  expect(reviewButton(false, 0, 0)).toBe(false);
  expect(reviewButton(false, 2, 2)).toBe(false);
  expect(reviewButton(false, 3, 2)).toBe(true);
  expect(reviewButton(true, 0, 0)).toBe(true);
});
