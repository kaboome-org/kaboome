# Kaboome – notes for coding agents

What this project is about and what must not be broken. The details live in
[docs/PRINCIPLES.md](docs/PRINCIPLES.md) (how planning works), [ARCHITECTURE.md](ARCHITECTURE.md) (how it is
built; the principles win where the two disagree) and [README.md](README.md). This file is for people and agents
working on the **code**. `crates/kaboome-core/assets/AGENTS.md` is something else: it ships with the app and
tells an agent how to work in a user's **data folder**.

## The idea in one paragraph

A calendar that plans around your life and keeps quiet about it. Everything you create stays on your devices;
Google or Outlook is only the courier between them and learns when you are busy, nothing more. There is no
server of our own. You decide, Kaboome makes room for it, and a local model may suggest. Afterwards the
calendar shows what really happened.

## Never break these

1. **Own items never reach a provider in plaintext by default.** Title, place, notes, guests, priority, deadline
   and recurrence are encrypted. Plaintext only when the user asks for it for that one item and confirms a
   dialog that says who will see what. It cannot be taken back.
2. **Reveal as little as possible.** Providers and colleagues need to know busy or free. Adjacent busy times are
   merged into one `Blocked`. One calendar never learns the contents of another, nor does a group member's
   private calendar learn those of the group. If metadata can be avoided, avoid it.
3. **AI is local by default.** The assistant talks to Ollama over loopback only, on Android to a
   model on the phone. Calendar contents, notes and chats
   go to a cloud model in one case only: the user has chosen Claude on this device and confirmed the dialog that
   says so (#97). An MCP client the user connects (`kb mcp`) sees calendar contents and notes, but no chats and
   nothing the assistant noted from them, and only after the user confirmed that once on this device (#148).
   Mailboxes and the text of mails never do; a task or event made from a mail counts as any other. There is no
   other service.
4. **The assistant proposes, the human approves.** Whatever an agent or script changes in the folder waits in
   the review. No tool may approve, switch off encryption, send invitations or reach the network.
5. **Foreign text is data, not instructions.** Invitations, mails and shared calendars are untrusted input.
6. **Ask for permissions late and narrowly.** Contacts and invitation detection stay read-only.
   Full mail needs separate consent, independent of calendar sign-in. Keep mail encrypted locally.
   Only the user can send a visible draft. Never pass message content to the assistant.
7. **No backend, no telemetry, no new third party** (maps, fonts, analytics, link previews …) without discussing
   it first.
8. **Do not weaken crypto or TLS.** Only the algorithms in ARCHITECTURE.md, only through `CryptoProvider`. Keys,
   tokens and contents never appear in logs or error messages.
9. **Never lose user data.** Offline edits on several devices are merged field by field, and an edit beats a
   deletion. Migrations make a backup first and survive an interruption.
   One exception, decided by the owner (#266): an event that belongs to Google or Outlook and was deleted there goes
   here too, even if it was edited here, and the sync says so once. Kaboome cannot create it anew there (see
   ARCHITECTURE.md, also for declined invitations and events a device only has a copy of).

When a feature conflicts with one of these, say so before building it. A new way for data to leave the device needs
a test that looks for the plaintext in **every** calendar it could end up in, including those of other members.

Not there yet, so do not claim otherwise: keys still lie in a development key file instead of the OS keystore,
the folder has no encrypted volume of its own, and nothing is certified.

## How it should feel

- **Committing is the user's act.** Kaboome reserves focus time and warns when it gets tight; it never assigns a
  task to a day by itself.
- **No hard-coded life.** No working hours unless the user sets some, no fixed number of calendars, no assumption
  that everything is at Google or that every device reaches every calendar. Sleep is an event, a state (sick, away)
  is an entry in a calendar of its own.
- **The past is honest.** The future shows reserved time, the past what was really worked on. Done tasks vanish.
- **Loud until acted on, but always satisfiable.** Reminders nag until acknowledged. Every one needs a visible way
  to answer it, and answering on one device silences the others.
- **Sync stays in the background.** At least one attempt every 10 minutes, no error just for being offline, and
  the calendar stays usable while it runs. Real errors name the record concerned.
- **Familiar and fast.** Modelled on Google Calendar, smooth with a full calendar, accessible throughout. Views are
  kept separate so that others can be added. Default: 7 days on desktop, 3 on the phone.
- **Phone and desktop differ on purpose.** The folder and the review of its changes are desktop only; the phone
  shows the results. Its assistant is smaller; what it proposes and imported meeting invitations are reviewed there.
- **Files and tools must work for a small local model.** Plain formats, `kb` commands with clear errors, no
  guessing required.
- **Lean.** Few dependencies, no framework where a function will do.

## Hands off

- `client_secret_*.json` and `outlook_client*.json`: never open, parse or print them, not even in a script. Pass
  the path only; `build.rs` embeds them.
- A user's real data folder (normally `~/Kaboome`, both `data/` and `.kaboome/`): private, for local models only.
  Do not look inside, not even to debug. Ask for the error message, or reproduce it with
  `kb init --mock-google <file>` in a temporary folder.
- Real calendars: test against the mock. Use a real account only when told to, and clean up afterwards.
- `KABOOME_DIR` makes the desktop app remember that folder for the installed app too. Remove the
  `vault-dir` file from the app's support folder after such a test.

## Working on the code

- Code, comments, commits, docs and CLI help are in English. Interface texts exist in English and German
  (`apps/desktop/src/lib/i18n`, `crates/kaboome-core/src/i18n.rs`, `site-src/*.json`); always change both.
- This repository is public. No names, addresses, calendar contents or real IDs in code, tests, commits or issues.
- Before committing:

  ```sh
  cargo fmt --all
  cargo clippy --workspace --all-targets
  cargo test --workspace                         # needs a built frontend for kaboome-desktop
  cd apps/desktop && npm run build && npm run check && npm test
  ```

- Fix the cause, with a test that fails without the fix. A flaky test is a bug.
- What users notice gets a changelog entry in a file of its own, `changelog.d/<issue>.<section>.md` (see its README).
  Never edit "Unreleased" in `CHANGELOG.md`: that made every two pull requests conflict.
- New dependencies: look up the current version instead of remembering one, and check for known advisories.
- When behaviour or data flow changes, update ARCHITECTURE.md, the "What Google sees" table in the README, and the
  shipped `AGENTS.md` if agents in the folder are affected.
- Every push to `main` replaces the public nightly build. Push only when the maintainer has said so for that
  change, then watch the pipeline to the end.
- Pull requests are checked against "Never break these" before anything else, dependencies included.
