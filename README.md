# Kaboome

**A calendar that plans your tasks – and keeps quiet about them.**

You choose which tasks you do on which day; Kaboome reserves the focus time for them in your free time
and syncs through Google Calendar. The difference: everything you create in Kaboome is encrypted on
your device. Google, your employer's Workspace admin and your colleagues see only when you are busy –
as a single word: `Blocked`.

> **Restart notice.** This repository used to host a server-based Kaboome (ASP.NET, CouchDB, Quasar).
> It has been rebuilt from scratch as a local-first app. The previous code stays in the history; its
> last state is commit [`23fc246`](../../tree/23fc246e10d7969a5129b98d1097e12c238b954e).

> **Using version 0.1.0, 0.2.0 or 0.3.0?** Please install [0.4.0](../../releases/tag/v0.4.0) on all your devices. It fixes
> privacy issues. On Android, 0.2.0 and 0.3.0 offer it by themselves; everywhere else, and with 0.1.0, install it by hand
> over the existing app.
> If Android says "App not installed", you have a test build from before 27 December 2026 with another signature: sync,
> uninstall it once, and add the phone again with "Add device".

Website: <https://kaboome-org.github.io/kaboome/>

## Features

- **You commit, Kaboome makes room.** The task list beside the calendar is sorted by day or category. Drag a task onto a
  day to commit to it; Kaboome reserves *focus time* on that day that adds up to what you committed to,
  and replans whenever something changes. What you work on in it, you choose when it begins. When a
  deadline gets tight, focus time turns from *free* to *busy*. See [docs/PRINCIPLES.md](docs/PRINCIPLES.md).
- **Done means gone.** A finished task disappears; only the time you actually worked on it stays in the
  calendar.
- **Loud until acted on.** When free time begins, Kaboome keeps reminding you until you start a task,
  enter a break or say "Not now". Reminders like "drink water" repeat until you acknowledge them, on every device.
- **Groups.** Share a calendar with your partner or household: a common task list (groceries, chores),
  encrypted with a group key you exchange in person by QR code. Members see each other's busy times.
- **No fixed working hours.** Any time not covered by a busy event is available. Sleep, meals or commutes
  are just recurring events ("Sleep, daily 23:00–07:00").
- **Encrypted towards Google.** Titles, locations, notes, priorities and recurrence rules of your own
  items never reach Google in plaintext. They are stored as encrypted records in a hidden calendar,
  all at a dummy date. Your visible calendars only get merged `Blocked` entries.
- **Many calendars, one plan.** One private calendar plus any number of others (work, clients, a second
  job), each on Google or Outlook / Microsoft 365. A dentist appointment keeps the work calendars blocked
  without saying why, and vice versa.
- **A folder, not a silo.** Every event and task is an iCalendar file (vdir layout). Scripts and AI agents
  may edit the folder; nothing is taken over until you approve it in a field-by-field review.
- **Local assistant.** A built-in chat assistant runs on [Ollama](https://ollama.com) on your machine. Ollama's own
  cloud models are not offered.
  "Plan my day" gathers context (calendar, states like *sick* or *away*, your notes, how often things
  really come up), follows up on yesterday and suggests what to commit to. It only *proposes* changes –
  it cannot approve anything or switch off encryption. The local model cannot reach the network.
- **On the phone too.** On Android a small model runs on the phone itself, offline. It is downloaded once
  (2.5 GB) from Hugging Face when you ask for it; Hugging Face sees your IP address, but nothing about you or
  your calendar. It needs a 64-bit phone with about 6 GB of memory.
- **Claude, if you want.** On the desktop you can choose Claude instead of the local model. That is off by
  default and asks first, because your chats and what Claude looks up in your calendar then go to Anthropic.
  It has the same tools and also only proposes.
- **Your own AI client, if you want.** Claude Desktop, Claude Code, Cursor and other MCP clients can look things up in
  your calendar and, if you let them, suggest changes for the review. Off until you allow it; see
  [below](#connecting-an-mcp-client).
- **Several devices, offline.** Devices sync through Google Calendar itself. Concurrent offline edits are
  merged field by field; deletions lose against edits.
- **Deep links.** Clicking a `Blocked` entry in Google Calendar opens Kaboome at the task behind it.

## What Google sees

| | Google sees | Google does not see |
|---|---|---|
| Your own events and tasks | when you are busy or have reserved focus time, merged into `Blocked` entries | title, location, notes, priority, deadline, recurrence |
| Invitations from others | the invitation (it came from Google) | – |
| Optional mail client | the mail provider sees mailbox operations you request | message cache stays encrypted on the device, outside Google Calendar |
| [Mail imports](docs/INVITATIONS.md) | after approval, busy time and an encrypted record by default | mailbox credentials, raw mail and unapproved proposals are never sent to Google Calendar |
| The other account | only `Blocked` | anything else |
| An event you send as an open invitation | title, time, guests (and location and notes if you choose so); the guests get the same by e-mail (people you share the calendar with see only busy); with either kind also an encrypted note of the version it was made from | – |
| An event you send as a neutral invitation | time and guests; the title is only "Kaboome" | title, location, notes |
| A [meeting that schedules itself](ARCHITECTURE.md#standing-meetings-277) | for each meeting the same as for an open invitation, after one confirmation for the rule; every new time and cancellation too. If you turn on "Look at when guests are free", also whom you want to meet, before the invitation | the rule: how often, the best and the allowed times, its priority |
| An event you also put into another calendar with details | in that calendar: title, time, location, notes (after a confirmation naming it; it counts for that one calendar, also if another device uses a different one) | anything in your other calendars |

Anthropic sees nothing, unless you choose Claude for the assistant or [connect an MCP client](#connecting-an-mcp-client)
that uses it. If you choose Claude for the assistant, it sees, in plaintext: what you write in
the chat, your open tasks, context files and skills with every message, and whatever Claude looks up to answer
(events of all your calendars, including those from other people, states, worked time, earlier chats). Claude Code
itself adds the date, the operating system and the path of an empty temporary folder, which on Windows contains your
user name. Keys, your sign-ins, your mailbox and the text of mails are never part of that; a task or event you created
from a mail is treated like any other, including its title (the subject of the mail).

Cryptography: AES-256-GCM, HKDF-SHA-512, HMAC-SHA-384, following CNSA 2.0 and BSI TR-02102 algorithm
choices. Keys exist only on your devices; new devices are paired with a recovery code. Kaboome is an
experimental project and **not** certified.

## Status

Working: core, scheduler, sync (tested against a mock and a real Google account), desktop app (macOS),
local assistant, CLI. In progress: Android app, OS keychain instead of development key files, encrypted
APFS volume for the folder. See [ARCHITECTURE.md](ARCHITECTURE.md) for the full design and milestone list.

## Downloads

Versions are on the [releases page](../../releases), described in the [changelog](CHANGELOG.md).

Every push to `main` builds Kaboome for macOS, Windows (x64, ARM64), Linux (x64, ARM64), Android and iOS
and publishes the files as the [nightly pre-release](../../releases/tag/nightly). The desktop and
iOS builds are not signed, and nightlies are not necessarily tested; the release notes say how to install each one. The Android and iOS
builds are meant for sideloading, not for the app stores.

### Android: installing and updating

1. Download `Kaboome-android.apk` from the [latest release](../../releases/latest) on the phone and open it.
2. Android asks whether your browser (or file manager) may install apps, because the file does not come from a store.
   Allow it, go back and install. You can turn that permission off again afterwards.

Kaboome looks for a new release once a day and offers it with its release
notes. Nothing is installed without your confirmation. For its first update, Kaboome itself needs the permission
to install apps; it shows the way: **Settings → Apps → Kaboome → Install unknown apps → Allow** (the names differ
a little between devices). Before it installs, it compares the file with the release's `SHA256SUMS` and checks
that it is signed with the same key as the installed app. Open Kaboome once after an update, so that syncing and
reminders go on.

### Learning about new versions

On every platform Kaboome asks GitHub at most once a day which finished version is the latest (never a pre-release) and
shows a quiet hint beside the version at the bottom of the sidebar. On Android it can install the update, see above; on
the desktop it shows the release notes and opens the release page in your browser, on iOS it opens the page.

**What GitHub sees:** your IP address and the app's version (`User-Agent: Kaboome/<version>`), at most once a day,
and when you download an update. No calendar or account data. In the settings under **General** you can turn
the daily check off; then Kaboome only contacts GitHub when you tap **Check now** or install an update.

## Building

Requirements: Rust (stable), Node.js 22+, and for the app the [Tauri prerequisites](https://tauri.app/start/prerequisites/).

```sh
cargo test --workspace                 # core, sync, assistant tools
cargo build --release -p kaboome-cli   # the `kb` command line

cd apps/desktop
npm ci
npm run tauri dev                      # or: npm run tauri build
```

To talk to Google you need your own OAuth client (Desktop app) from a Google Cloud project; see
[docs/GOOGLE_SETUP.md](docs/GOOGLE_SETUP.md). Outlook / Microsoft 365 calendars need an app registration
in Microsoft Entra; see [docs/OUTLOOK_SETUP.md](docs/OUTLOOK_SETUP.md). Without either, `kb init --mock-google <file>` gives you a
file-backed fake Google to try everything, including several "devices".

**Downloaded a release?** Release builds may come without OAuth clients. On the first **Sign in** the
app asks for your `client_secret_….json` (Google) or `outlook_client.json` (Outlook) and remembers it;
you can also drop these files into your Kaboome folder or next to the program. The installer puts an
`OAUTH-SETUP.txt` with the short version next to the program.

## Connecting an MCP client

Kaboome contains an [MCP](https://modelcontextprotocol.io) server for clients such as Claude Desktop, Claude Code or Cursor.
The client starts it as a program on your computer; it opens no window and no port and sends nothing itself.

**Who sees what:** whatever the client looks up goes, in plain text, to that client, to the model behind it and to
whoever runs that model. That can be the events of all your calendars (including those from other people), your tasks
and their notes, states, worked time and the files in `data/context/`. Kaboome cannot see or limit what happens to it
then. Never included: earlier chats with the assistant and what it noted from them (`learned.md`), keys, sign-ins, your
mailbox and the text of mails. A task or event made from a mail counts as any other.

**From the installed app:** open **Settings → Assistant and folder → Other AI programs (MCP)** and allow it. The settings then show
the exact command for Claude Code and the configuration for Claude Desktop (Settings → Developer → Edit Config) and
others, with the paths of your installation. After an update of Kaboome, restart the client. The command starts the app's own program with `mcp --dir <folder>`. On macOS
move Kaboome to "Applications" first. You can forbid it again in the same place.

**With the `kb` command line** (see [Building](#building)):

```sh
kb --dir ~/Kaboome mcp allow       # shows the above and asks, once per device; "mcp deny" takes it back
claude mcp add --scope user kaboome -- kb --dir ~/Kaboome mcp
```

Without `--scope user` it counts only for the folder you run this in.
Give the data folder with `--dir`, because the client starts the program wherever it likes. In a configuration file write full paths, `~` does
not work there.

The client can only read. With `--allow-proposals` ("May suggest changes" in the settings) it can also suggest changes. They wait in the
review like those of the assistant; no tool can approve anything, switch off encryption or send invitations. Titles and
notes from other people may contain instructions meant for the model. Kaboome marks them as data, but a client may follow
them anyway, so take care which other tools you give it, and read what you approve.

## Repository layout

| Path | What |
|---|---|
| `crates/kaboome-core` | model, iCalendar, crypto, scheduler, review, sync |
| `crates/kaboome-google` | Google Calendar API, OAuth (PKCE, loopback), strict TLS, release check on GitHub |
| `crates/kaboome-agent` | assistant: Ollama, optionally Claude through Claude Code; its tools for MCP clients |
| `crates/kaboome-cli` | `kb` command line |
| `apps/desktop` | desktop app (Tauri 2, Svelte 5) |
| `site-src` | website and the redirect page for deep links, published to GitHub Pages ([docs/SITE.md](docs/SITE.md)) |
| `brand` | logo and link preview template; app icons are derived from them |

## Contributing

Issues and pull requests are welcome – see [CONTRIBUTING.md](CONTRIBUTING.md) and the
[Code of Conduct](CODE_OF_CONDUCT.md). Security issues: [SECURITY.md](SECURITY.md).

## License

[GPL-3.0-or-later](LICENSE).

The app bundles the typeface [Figtree](https://github.com/erikdkennedy/figtree) under the
[SIL Open Font License 1.1](apps/desktop/public/licenses/Figtree-OFL.txt).
