# Changelog entries of the next release

One file per change, so that two pull requests never edit the same lines. At a release they are put together into
[CHANGELOG.md](../CHANGELOG.md) and removed here.

**Name:** `<issue or pull request>.<section>.md`, with the section `security`, `added`, `changed` or `fixed`. For a second
entry of the same kind: `<number>-<word>.<section>.md`.

`223.fixed.md`:

```md
- If you answered a reminder on a device whose clock was ahead, your other devices stayed silent until that time. (#223)
```

- For people who use Kaboome: what they notice, not what changed in the code. No entry for tests, refactoring or CI.
- It starts with `- `; further lines are indented by two spaces, up to 120 characters. It ends with the number, `(#223)`.
- `node .github/scripts/changelog.mjs check` says what is wrong, `… preview` shows how it will look.
