import { expect, test } from "vitest";
import { foundLinks } from "./found";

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
