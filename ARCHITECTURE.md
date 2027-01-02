# Kaboome – Architecture

A calendar that reserves focus time for the tasks you commit to. No backend of its own:
Google Calendar is the sync medium between devices, and locally everything lives in a
CalDAV/vdir-compatible folder.

> **Design principles** in [docs/PRINCIPLES.md](docs/PRINCIPLES.md): focus blocks instead of task blocks,
> tasks committed to days by the user, an assistant that plans with context, groups, done tasks disappear,
> loud until acted on, follow-up on yesterday. Where this document and the principles disagree, the
> principles win.

## Decisions

| Topic | Decision |
|---|---|
| Sync medium | The **private** calendar (Google Calendar API or Microsoft Graph). Plus any number of further calendars (work, clients …), each on Google or Outlook |
| Backend | None. Each app (desktop, Android) syncs with the providers itself |
| Confidentiality | Towards Google. Events/tasks created locally are **fully** encrypted by default (title, location, description). Plaintext only when explicitly requested per item |
| What Google sees | Only merged "Busy" blockers in all connected calendars, plus native events. The records are stored encrypted at a dummy date in the calendar "Kaboome" |
| Attendees | Own events can carry a guest list (`ATTENDEE` with `CN`, `ROLE`, `PARTSTAT`), stored encrypted with the event. Suggestions come from the people in the user's calendars, their groups and, opt-in per account, the provider's address book (Google People API `contacts.readonly` + `contacts.other.readonly`, Microsoft Graph `People.Read`, asked for by incremental consent only when turned on). Address books are cached in `state.db` only, never synced or written to a calendar. **Invitations**, chosen per event (`X-KABOOME-INVITE`): `PRIVATE` (default, nobody notified), `OPEN` (a native event with the guests in the home calendar; the provider sends the invitations; provider and guests see title, time and guest list), `OPEN-DETAILS` (plus location and notes) or `NEUTRAL` (titled "Kaboome" with only the link back into the app; guests get the time blocked). Choosing a mode that shows more than before, or adding a guest to an invitation the provider sends, needs a confirmation naming what provider and guests see (in the editor and in the review). Answers (`responseStatus`) are read back into `PARTSTAT`; Kaboome never writes because of an answer (except for [standing meetings](#standing-meetings-277)). Changes go out as updates, deleting or switching back to private cancels with notifications; once over, the invitation is left alone. Recurring events cannot be sent as invitations yet. Invitations from others remain a provider matter |
| Free/busy | Configurable per item (`TRANSP`). Task blocks start as *free* and become *busy* once deadline pressure gets too high. Only busy is visible at Google |
| Accounts | Exactly one mandatory account `private` (sync medium holding the data calendar), plus any number of others with a stable ID (`work`, `acme` …). Each calendar receives the busy times of all the others only as blockers, never in plaintext. The account list (ID, name, provider, tombstones) is synced between devices as one encrypted record `accounts` in the data calendar and merged entry by entry (higher HLC wins); removed IDs are never reused. Removing an account signs it out, cleans up blockers/mirrors and moves its own items to `private` |
| Calendars | Kaboome calendars (`private`, `work` …) are logical. Each device stores which provider calendar backs them (default: the Google primary calendar, selectable). Two Kaboome calendars may use the same login, just not the same calendar |
| Devices without access | Not every device has to reach every calendar (a private phone without the company login). A device with access stores encrypted copies (`mirror`) of the events in the data calendar, from 30 days back up to the planning horizon. Devices without access read them, plan with them in the same way and leave other devices' blockers alone. On those devices the copies are read-only |
| Sign-out / switch | Signing out removes all "Blocked" entries in the calendar (including those of other devices) and the mirrors; plaintext copies stay, because Google could read them anyway. Switching calendars removes everything Kaboome created, including the plaintext copies. In both cases the device forgets the calendar's events locally. Removing a calendar moves Kaboome's own events and tasks in it to `private`, encrypted: plaintext and invitations were released for the removed calendar only. Without a network connection this is reported and only cleaned up locally |
| Local folder | vdir in plaintext inside a dedicated encrypted APFS volume that is mounted only while the app is unlocked. No Git. Changes in the folder are never taken over automatically, but approved during sync in a review view. Intended for a **local** AI harness |
| New devices | Pairing via QR code from an existing device or via recovery code |
| Conflicts | Several devices may write offline at the same time. Field-by-field 3-way merge, the scheduler is deterministic, event IDs are deterministic |

## Stack (goal: secure and lean)

- **`kaboome-core`** (Rust): data model, iCalendar/vdir, crypto, Google client,
  merge and scheduler. Few dependencies: `zeroize`, `ureq`, `rusqlite` (bundled).
  Crypto goes through the `CryptoProvider` trait, implemented with the
  FIPS 140-3 validated module of each platform (see Crypto).
- **`kaboome-cli`** (Rust): `kb sync`, `kb schedule`, `kb task …`. For scripts and the AI harness.
- **App**: Tauri 2 (system WebView, no bundled Chromium) + Svelte 5.
  Custom week and day views modeled on Google Calendar instead of a large calendar library.
  Strict CSP, no remote content, minimal IPC permissions.
- **Android**: the same Tauri app, plus a small Kotlin plugin for background sync via WorkManager.
- **Secrets** (keys, OAuth refresh tokens): wrapped with a hardware-backed key
  in the operating system's keystore (see Crypto). Never in the folder.

## Crypto

**Goal:** meet the strictest publicly known requirements at the same time.
- **NSA CNSA 2.0**: the algorithm suite for US systems up to TOP SECRET, the strictest publicly known one.
- **FIPS 140-3**: validated cryptographic modules.
- **BSI TR-02102-1**.

Only approved algorithms are used, and they run in validated modules.
Certification of the product itself (Common Criteria, NSA CSfC) is out of reach for a private project.

**Principle:** The design is purely symmetric. AES-256 and SHA-384/512 are considered secure even against
quantum computers. There is no RSA or ECC key exchange whose recording could be decrypted
later ("harvest now, decrypt later").

| Purpose | Algorithm |
|---|---|
| Encryption | AES-256-GCM with 128-bit tag (SP 800-38D) |
| Key derivation | HKDF-SHA-512 (SP 800-56C Rev. 2) |
| IDs and check codes | HMAC-SHA-384 (FIPS 198-1) |
| Key wrapping | AES-256-KW (SP 800-38F) |
| Randomness | DRBG of the respective module (SP 800-90A) |

| Platform | Validated module | Protection of keys at rest |
|---|---|---|
| macOS | Apple CoreCrypto | Keychain, this device only, unlocked with Touch ID or password. The Secure Enclave cannot hold AES keys |
| Android | BoringCrypto via Conscrypt | StrongBox: AES-256 wrapping key in the security chip, unlocked with biometrics |
| Windows | CNG | TPM 2.0 |
| Linux | aws-lc-rs in FIPS mode | TPM 2.0, if present |

### Keys
- **Master key `K`**: 256 bits; on every device it is stored only wrapped with the hardware key (AES-KW).
  - `K_enc = HKDF(K, "kaboome/enc/v1")` for encryption.
  - Each `K` has a `key-id`, which is stored in the envelope.
- **ID key `K_id`**: 256 bits, long-lived. It survives a rotation of `K`, because the Google event IDs must stay stable.
  Anyone holding an old `K_id` cannot recover any content from it.
- **Cryptoperiod** (SP 800-57):
  - Regularly every 12 months a new `K`. It is distributed via the Kaboome calendar, encrypted with the old `K`.
    Afterwards the devices re-encrypt all data at Google in the background.
  - On device loss or suspected compromise: new `K` and manual re-pairing of all remaining devices.
    The lost device knows the old `K`, so the new one must not be distributed through it.
- **Recovery code** = `K ‖ K_id`, encoded in Base32 with a checksum.
  It is shown only once during setup and should be kept offline.

### IV
Deterministic construction according to SP 800-38D, section 8.2.1:
- Fixed 64 bits: random session ID, new on every process start.
- Plus 32 bits: an in-memory counter. If it overflows, a new session ID is generated.
- No counter is stored, so a backup restore cannot cause IV reuse.

### Device pairing
**Built today**: "Add device" shows the recovery code, as text and as a QR code. The QR code also carries the ID and
secret of the Google client the device uses, so that a phone needs no client file (`kaboome-google/src/pairing.rs`):
`kaboome-pair:1:{"code":…,"id":…,"secret":…}`.
- Only this QR code has the client. The text to copy and the QR codes of a new or rotated recovery code do not.
  Without a client on the device the QR code is the bare recovery code.
- The backend draws the QR code, so the client never reaches the page as text. The new device checks everything before it
  creates its folder and keeps the client like an imported file (`.kaboome/`, permissions 600). Errors repeat nothing of it.
  A client the new device's build contains anyway is not stored: the copy would hide the one of every later update.
- Versions that only know the recovery code refuse it (`1` is not in its alphabet). An unknown version number asks for an
  update; unknown fields are ignored.
- **Whoever photographs it** has the keys, which are worth something together with access to the Google account, and the
  client, which opens no account but can be used in the name of the user's Google Cloud project. Remedy: rotate the
  personal key and create a new client secret.

**Planned**, so that `K` never appears on a screen:
1. After biometrics or password, the existing device generates a one-time transfer secret `T` (256 bits).
2. It stores `AES-256-GCM(HKDF(T, "pair"), K ‖ K_id)` as an event in the Kaboome calendar. The event is valid for 5 minutes.
3. It shows `T` as a QR code.
4. The new device is already signed in to Google. It scans the QR code, loads the event, decrypts it and deletes the event.
5. Both devices show a 6-digit check code from `HMAC(T, "sas")`, which you compare.

The QR code alone is useless without access to the Google account, and the Google account alone is useless without the QR code.
After 5 minutes both are worthless. Devices without a camera take `T` as text (52 characters) or the recovery code.

### Envelope
In the Google description: `kaboome:<v1|v2>:<key-id>:<base64url(iv12 ‖ ciphertext ‖ tag16)>`
- Algorithm: AES-256-GCM with `K_enc`.
- AAD = `version ‖ key-id ‖ kb_id ‖ kind`. This prevents anyone from swapping ciphertexts between events or types.
- `v2` (records, mirrors, the account list): the payload is compressed with Deflate before padding. `v1` (plain
  payload) is still read; group keys are sealed as `v1`.
- **Length limits.** Google cuts descriptions after 8192 characters and extended properties after 1024, without
  an error. An envelope longer than 8000 characters is split: the rest goes into the private extended
  properties `kp1`, `kp2` … (1000 characters each, at most 28: about 36 000 characters in all). A record that
  does not fit even so is not sent, and the sync says which one.
- Plaintext payload: CBOR with all content fields, the task metadata (priority, duration, deadline, constraints) and a hybrid logical clock (HLC) per field.
- **Padding** to multiples of 1 KiB. That way the ciphertext length reveals neither how long titles and notes are, nor whether it is a task, event or block.

### Further specifications
- **`kb_id`** = `HMAC-SHA-384(K_id, uid)`, truncated to 160 bits and base32hex-encoded.
  - Used as the Google event ID of the record. Blockers carry only an opaque marker in `extendedProperties.private.kb`.
  - Does not reveal local UIDs.
- **Plaintext events**: only on explicit request. They are additionally created as a real event in the primary calendar of the chosen account. The record in the Kaboome calendar stays encrypted.
- **TLS to Google**:
  - TLS 1.3 only, with `TLS_AES_256_GCM_SHA384`.
  - Hybrid post-quantum key exchange `X25519MLKEM768`.
  - Pinning to the Google Trust Services root certificates.
  - This is not fully CNSA 2.0 compliant, because Google offers neither ML-KEM-1024 nor P-384. Like the metadata, this cannot be avoided.
- **TLS to GitHub** (check for new versions, see [Android](#android)): as above, plus `X25519`, because
  `api.github.com` and `github.com` refuse ML-KEM and P-384 (checked 2026-12). Only for these two hosts; the
  downloads come from a host that accepts the strict profile. Such a connection is not post-quantum. That is
  acceptable only because it carries public data, never anything about the user.
- **Runtime**:
  - Keys are held in memory only while the app is unlocked, and are zeroed after use (`zeroize`).
  - `mlock`, no core dumps, auto-lock after inactivity.
- **Supply chain**: minimal dependencies, `cargo-vet` and `cargo-deny`, pinned lockfile, reproducible builds, signed releases.

## Mapping to Google

**Principle:** Google should only know when you are busy. Everything else is stored encrypted
in a single data calendar, at fake dates.

- **Account `private`** is the sync medium.
  - The hidden secondary calendar **"Kaboome"** contains one encrypted record per item:
    local events, tasks, focus and worked time, states, settings and pairing events.
  - All records are all-day events on a fixed **dummy date**.
    The real times and the recurrence rule are only in the ciphertext.
    So Google sees only the number of records (padded to fixed sizes), not when something takes place.
- **The calendars of all accounts** contain:
  - **Native events**: invitations and events you created in Google itself (plaintext, as before).
  - **"Blocked" entries**: Everything Kaboome itself shows is uniformly called "Blocked", without a location.
    - busy: local busy events, busy focus time (deadline pressure) and the native events of all other accounts
    - free: free focus time, only in its account. Colleagues can overbook it; Kaboome then replans.
    - Directly adjacent pieces are merged into **one** entry per kind (busy/free),
      even if they belong to different tasks or events.
    - The description contains only links back into the app. `<ref>` is `HMAC(K_id, "link" ‖ uid)`
      of the first entry in the merged piece: Google cannot read anything from it,
      Kaboome resolves it with the key and jumps there.
      - `https://<site>/open/#<ref>`: Google only makes http(s) links clickable.
        The static site (built from `site-src/`, served by GitHub Pages) redirects to `kaboome://`.
        The part after `#` never reaches the server. See [docs/SITE.md](docs/SITE.md).
      - `kaboome://open/<ref>`: for calendar apps that make custom schemes clickable.
    Plus only the marker `extendedProperties.private.kb`.
  - **Released plaintext events**: only on explicit request, in the chosen account.
  - **Invitations** (own events with `X-KABOOME-INVITE` other than `PRIVATE`): one native event per Kaboome
    event in its home calendar, ID `HMAC(K_id, "invite" ‖ uid)`, marker `kb=invite`, with the guests as
    attendees. The only writes that notify anyone (Google `sendUpdates=all`; Graph notifies by itself). Its
    fingerprint covers what Kaboome decides (title, time, guests), not the answers, so an answer never causes
    a write. It is stored with the entry as sent (`extendedProperties.private.kbf`), and every device compares
    with that: how the provider stores a title or address, or an edit made there, never mails the guests again.
    An invitation deleted at the provider is the user's decision: its event goes back to `PRIVATE`, the sync
    says so, and nobody is invited again unless the user asks for it. An invitation is only ever sent from the
    calendar it was confirmed for: signing out keeps the record that it was sent, and removing the calendar
    moves the event to `private` encrypted and as `PRIVATE`, while the guests keep what they got (the app says
    so before and after). Entries are created as private, so others who read the calendar see only busy.
    The home calendar gets no "Blocked" for it.
    Devices may use different calendars for the same account, so before the guests are invited, a `claim` record
    in the data calendar (sealed with the own key, ID `HMAC(K_id, "claim" ‖ account ‖ uid)`) says which calendar
    sends: an HMAC of provider and calendar (for Outlook also the login). Of two claims for one invitation the
    later counts on every device (Google accepts only one; Outlook has no self-chosen IDs, so two devices could
    write one within the same moment and both send). Devices using another calendar send nothing; their changes
    reach the guests through a device that uses that one. A device that cannot read the claim does nothing. The
    invitation carries the tag of its claim (`extendedProperties.private.kbc`): the same tag means the same
    calendar under another name (a renamed login); only one with another tag is cancelled as a duplicate, and
    one without (sent by an older version) is left alone. A claim that is gone while its invitation stands is
    made anew with the invitation's tag. The record goes when the event is deleted, private or in another
    account.
    If another device has changed the invitation meanwhile: the same content is not sent again, a device whose own
    event is behind waits for the next sync, and answers to the same time are kept. An invitation also
    says, sealed, from which version of the event's record it was made (`extendedProperties.private.kbv*`). If the record was damaged
    (see the sync), the guests may have got a change already that is missing in it. As long as the invitation names a version
    this device has not heard of, it only sends the parts (title, text, place, time, guests) that the user changed on this device
    (`invite_edits`; showing more or less, as "only the title", counts as a change of the first three) and leaves the others as they stand. Once the record contains that version, all is sent as usual (`sync/invited.rs`). Answers alone do not bring back
    an event that was deleted elsewhere; an edit does.
  - **"Also in calendar …"** (`X-KABOOME-ALSO`): an own event can be put into further calendars of the user,
    each either `BUSY` (the merged "Blocked" entry every other calendar gets anyway; listing it only makes the
    choice explicit) or `DETAILS` (a plaintext copy with title, location and notes). The home calendar
    (`X-KABOOME-ACCOUNT`, the folder) stays the owner and keeps its own choice (`X-KABOOME-ENCRYPT`). Copies
    are derived like blockers (`kb` = `plain`, ID `HMAC(K_id, "plain" ‖ uid ‖ start ‖ calendar)`): rebuilt on
    every sync, so edits and deletions follow, edits made in a copy at the provider are overwritten, and they
    go when the event is over or the calendar is removed (removing it also takes it out of `X-KABOOME-ALSO`).
    A calendar with a copy gets no "Blocked" for the same time. Devices that do not reach a calendar leave its
    copies alone. The first `DETAILS` for a calendar needs a confirmation naming it and its provider.
  - **Entries another person's Kaboome wrote** into a calendar of this user (`kb` = `plain`, another person's tag) are
    shown and planned around like native events, but not editable: their author's Kaboome would overwrite changes. In a
    group they are ignored, because its encrypted records show them. No "Blocked" elsewhere and no encrypted copy for
    the user's other devices yet: versions up to 0.2.0 ignore the entry and would delete both at every sync.
  - **A release counts for one calendar at the provider** (`X-KABOOME-RELEASED`, `<account>/<calendar tag>`), because
    another device may use another calendar for the same account. The tag is
    `BASE32HEX(SHA-384("kaboome/calendar" ‖ 0 ‖ binding)[..20])`, the binding being provider, login (Outlook only)
    and calendar ID. A copy with details, in the home calendar (`X-KABOOME-ENCRYPT:FALSE`) or a further one, is written
    only if the event carries the tag of the calendar this device uses for the account. Otherwise that calendar keeps
    "Blocked", and the app asks. Only the user's confirmation on a device that reaches the calendar sets a tag. What a
    file in the folder says there is ignored, a calendar that no longer gets details loses its tag, and events of a
    group carry none (the group's calendar is one for all its members).
    Versions before 0.2.0 do not know the property and drop it with their next change to the event: then it is
    "Blocked" everywhere until confirmed again. This is why it could be written without a release that only reads it.
  - **While a change waits in the review**, a newer version of the record at the provider is put off. What this device
    derives from the records (copies, "Blocked") then follows that version, not the older one here: what another device
    took back, changed or deleted does not return. An edit the user made here before is still sent, so that the others
    hear of it, but only over the version it was made on. If a newer one is there, the edit waits as well, but not
    **what it took back** (`Syncer::withdraw`): this device sends the newer version again without it, over its etag,
    with the same clock and everything else in it unchanged. It takes nothing over and keeps its base, so the other
    device's edit is merged after the review as usual. Which text counts is decided as in that merge. If this cannot be
    done, only the busy time shows. A sent invitation stays as it is until the review.
    On a computer and iOS most waiting changes hold up the whole sync. **What the user took back** of an event shown with
    details (hidden, encrypted again, rewritten or deleted) leaves the calendars all the same (`Syncer::push_taken_back`):
    first the copies, with "Blocked" in their place, then the record, so that the other devices do not put them back.
    Nothing is taken over and nothing else is sent: the record goes out as it was, with only the new texts and without the
    releases taken back. Times, occurrences left out and marks wait, as an occurrence moved out of a series is a new
    event, which waits too. If another device has written a newer version, that one record is read and what was taken
    back goes from it in the same way. If the record is gone or cannot be read, the edit waits. An event moved to
    another calendar and a sent invitation wait as well.
- **A calendar the provider refuses** (access withdrawn, read-only, deleted there) is left out of that sync and named
  in the report. The others get their entries, and the next sync tries it again. Any other error, and a refused data
  calendar, ends the sync. Such a calendar can still be exchanged for another one or signed out: Kaboome's entries
  stay in it then, and the app says so.
- **Blocker computation** per primary calendar `C`:
  - All busy intervals **except** the native events of `C` are united:
    local busy items as well as the native events and busy focus time of **all other** accounts.
  - Overlapping and directly adjacent intervals are **merged** into one blocker.
    Optionally, gaps shorter than X minutes are closed too (default 0).
  - An event that several calendars show themselves, with the same title at the same time, is not blocked in any of
    them: an invitation to someone whose calendar is connected here too arrives there as an entry of its own.
  - Plaintext events of one account therefore appear in the others only as part of a blocker.
- **Blocker IDs**: `HMAC(K_id, "blocker" ‖ C ‖ busy|free ‖ start ‖ end)`.
  If a merged interval changes, the old blocker is deleted and a new one is created.
- **Free focus time** appears only in its own account as a free "Blocked", not at all in the others.
- **The scheduler** reads the native events of all accounts.
  It recognizes its own blockers by the `kb` marker and **ignores them**, so no feedback loop arises.
- **What you see in the Google UI**: your native events and "Blocked" entries with a link back into Kaboome.
  Everything else is shown by the Kaboome app.
- **Future only**: "Blocked" entries and plaintext copies exist only for what is not over yet.
  As soon as an entry ends, Kaboome deletes it again on the next sync. In Google and Outlook, all that remains
  of the past is what was created there natively. Only Kaboome knows the complete past (actual times,
  passed focus time, checked-off events). Actual times never appear there, not even while they are running.
- **Groups** (see "Groups"): a group's calendar additionally holds the group's encrypted records.

## Providers: Google and Outlook

- One login per account and device (`.kaboome/dev-token-<account>`, meta `login.*.<account>`). `Router`
  (`kaboome-core/src/google.rs`) forwards each call to the account's provider; the sync sees
  only `CalendarApi`.
- **Google**: `crates/kaboome-google/src/api.rs`.
- **Outlook** (Microsoft Graph): `crates/kaboome-google/src/outlook.rs`, OAuth in `msoauth.rs`
  (public client, PKCE, loopback `http://localhost`, scopes `Calendars.ReadWrite User.Read offline_access`,
  rotating refresh tokens). Graph has no self-chosen IDs and no tombstones; the adapter
  emulates Google's behavior (Kaboome ID in an extended property, mapping in
  `.kaboome/outlook-<account>.state`, `get` of a deleted ID returns a tombstone, `update` revives it).
  Fetching via `calendarView/delta` (30 days back to 400 days ahead; data calendar around 2000-01-01).
  The data calendar cannot be hidden in Outlook. TLS: Microsoft offers no ML-KEM, the connection
  ends at P-384. Setup: [docs/OUTLOOK_SETUP.md](docs/OUTLOOK_SETUP.md).

### Optional mailboxes (desktop and Android)

After calendar sync the app reads new Inbox messages over IMAP with implicit TLS
or via a separate read-only Gmail or Microsoft Graph grant. Calendar sign-in grants
no mailbox access. Kaboome parses MIME locally and discards the raw messages.
The `imap` crate panics on some unusual but allowed answers, which would end the app. `mail/tidy.rs` sits between it and
the TLS connection and lets only the kinds of answers through that were asked for; message contents pass unchanged.
A mail server may be slow or never answer, so nothing waits for one. The check runs on a thread and a folder connection
of its own (`autosync::check_mail`), one at a time, and holds no lock over a request. What came back is written in short
steps under the folder's gate (`Inbox::change`): each reads the stored mailbox again, so that what the user did meanwhile
stays, and writes nothing if the mailbox was disconnected or connected anew (`Inbox::born`). The mail client's commands
work the same way. Locks are taken in the order sync, app folder, gate; mail never takes the sync's. An invitation that
arrives during a calendar sync is left alone by it, like one that waited before.
It seals the app password or refresh token, connection time, cursors and undated
meeting suggestions in the local `.kaboome/state.db` with the vault keys. None of
that state syncs. The development keystore still keeps those keys on disk.
Calendar invitations already known by UID stay with their provider. Other invitations,
changes and cancellations go through folder review. Approval syncs an encrypted
personal event by default and sends no RSVP. See [Invitation setup](docs/INVITATIONS.md).

The full client is a second opt-in. OAuth grants use Gmail modify/send or
Graph Mail.ReadWrite/Mail.Send. IMAP uses the configured TLS connection.
Reading a folder or opening a message does not advance the invitation cursor.
The reader prefers plain text and tokenizes HTML into inert text locally.
Folder headers and the last 20 opened texts per folder are sealed separately in
device metadata under `mail.*`. They rotate with the personal key, are purged
on disconnect or login replacement, and never enter the data calendar.
The app renders untrusted messages as text. No remote resources load.

On Android, placing the Mail widget enables a private `mail-widget.json` snapshot.
It holds pending invitation summaries, sender, times and join links. With a separate
opt-in, the app reads recent headers independently of the import cursor and keeps
a sealed cache per inbox. The widget shows the newest ten across accounts.
No message bodies, calendar notes or credentials enter this snapshot. Removing the
last widget deletes it. Android backup is disabled.
Taps go through private, atomically renamed files under `mail-actions/`. The app
checks the keyed digest of the pending change against the sealed import record
under the vault lock before applying the normal review action. A stale tap cannot
approve a newer proposal. Link-only drafts need times in the app.
Authenticated pending mobile invitations leave calendar sync running. Pull and
push skip those UIDs and retain the pull cursor for deferred remote changes.
Other unreviewed folder edits still block sync. Personal key changes reseal the
local inboxes and review records.

## Local folder (vdir)

The folder lives in the encrypted volume. There is **no Git**.
Whatever is changed in the folder is never taken over by the app automatically, only during sync with your approval.

```
Kaboome/                    # encrypted APFS volume
  data/                     # working folder for you and the harness
    AGENTS.md               # rules for AI harnesses (Kaboome's: kept current, edits backed up to .kaboome/)
    skills/                 # example skills; the place for one's own agent rules
    calendars/
      private/<uid>.ics     # VEVENT: native events (Google/Outlook) and local events
      work/<uid>.ics        # one folder per calendar ID
    tasks/<uid>.ics         # VTODO
    blocks/<uid>.ics        # VEVENT: focus time (scheduler) and worked time (RELATED-TO → task)
    states/<uid>.ics        # VEVENT, X-KABOOME-KIND:state: sick, away … with rules
    context/                # notes for the assistant: event calendars, holidays, learned.md
                            # (never reviewed or synced; the assistant writes learned.md)
  .kaboome/state.db         # app state (off-limits for the harness)
```

- **Migration** (layout 2): folders of older versions (`calendars/privat`, `calendars/beruflich`, native UIDs
  `privat-<id>`) are moved to `private`/`work` on first open (`kaboome-core/src/migrate.rs`):
  first a backup `state.db.bak-v1`, then write the new files (unreviewed changes are preserved),
  flush once, delete the old ones, then `state.db` (snapshot, `remote`, `owned`, `sync_tokens`, logins) in one
  transaction. Interruption-safe: a restart resumes. Blockers and mirrors get new IDs and are
  replaced on the next sync. Old names are still understood when reading (records from other devices).
- **Snapshot**: `state.db` holds the last confirmed, canonical version of every item.
  What Kaboome saves goes into it first, in the same step with a note of the files still to be written and what they said until
  then (`unwritten`, `vault/files.rs`). If the app ends before the files are done, whoever opens the folder next finishes them, or
  the old files would wait in the review as edits. A file that says something else by then was edited, and is shown there.
  Once, a folder is looked through for what versions up to 0.4.0 left like this; a file replaced or removed for that is kept in
  `.kaboome/left-behind/`.
  This is the "in-memory state", stored persistently.
- **Sync button**:
  1. The app compares `data/` with the snapshot.
  2. Differences appear in the **review view**.
  3. What you approve goes into the snapshot and is pushed.
  4. What you reject is reset to the snapshot in `data/`.
  5. Then pull, rescheduling and push.
- **Background sync** (Google changes and scheduler) keeps running automatically.
  However, it updates the snapshot and `data/` only for items that were **not** changed in the folder.
  If a file was changed locally and remotely at the same time, the conflict appears in the next review as a 3-way view.
- **Canonical writing**: fixed property order, no unnecessary rewriting,
  `DTSTAMP` only on real changes. Only real changes count as differences.

### Review view
The view is prepared semantically, not as a text diff:
- One entry per item: new, changed or deleted.
- Before and after per field, e.g. "Title: A → B", "Priority: 3 → 1".
- Time changes on a mini timeline ("Tue 10:00 → Wed 14:00").
- Approval or rejection per item, or everything at once.
- The raw ICS diff is available as an expandable fallback.
- **A decision counts for what was shown.** Every entry carries a stamp, a hash of both sides of the change. Approving and
  discarding send it back (`Vault::approve_shown`, `reject_shown`); if one of the changes was edited or decided since,
  nothing is done and the view shows the new state.

### iCalendar properties
- Standard: `PRIORITY` (1–9), `DUE`, `DTSTART`, `DTEND`, `RRULE`, `EXDATE`, `TRANSP` (OPAQUE/TRANSPARENT),
  `RELATED-TO` (worked time → task; focus time has none), `STATUS`, `CATEGORIES` (task: its category)
- Custom: `X-KABOOME-DURATION`,
  `X-KABOOME-DAY` (task: the day the user committed it to, `20261102`),
  `X-KABOOME-BLOCK` (task: the focus block of that day it is meant for, optional),
  `X-KABOOME-BY` (group task: the member tag of whoever took it on),
  `X-KABOOME-RULE` (state: `pause=<uid>`, `effort=<uid>/PT30M`, `nofocus`, `focusmax=PT2H`, `focushours=MO,TU/09:00-17:00`; repeated),
  `X-KABOOME-ACCOUNT` (calendar ID, e.g. `private`, `work`),
  `X-KABOOME-ENCRYPT` (default `TRUE`), `X-KABOOME-PINNED` (focus time: stays where it is; own event: "Keep this time",
  see "Safeguards on approval"),
  `X-KABOOME-ALSO` (own event: further calendars it shows in, `work=DETAILS,acme=BUSY`; merged as a set, the more
  private choice wins if both survive),
  `X-KABOOME-RELEASED` (own event: the calendars at the provider its details were confirmed for; written by Kaboome only,
  merged as a set),
  `X-KABOOME-STATUS` (block: `RUNNING` or `WORKED`, absent = planned),
  `X-KABOOME-DONE` (own event or recurring task: checked-off occurrences as a UTC list, e.g. `20261102T060000Z,20261103T060000Z`),
  `X-KABOOME-TICKS` (task: the checklist log, see "Checklists and habits")

### Safeguards on approval
Whatever was changed in the folder is treated as untrusted input.
1. **Encryption**: If an item sets `X-KABOOME-ENCRYPT:FALSE`, or `DETAILS` for a calendar in `X-KABOOME-ALSO`
   that had no plaintext from it before, it is marked red in the review and needs an additional confirmation.
   Plaintext at Google cannot be undone.
2. **Validation**: Invalid or unparsable items cannot be approved.
3. **Native events**: Changes are always pushed with `sendUpdates=none`.
   Removing one (in the app, or via a deleted file after approval) deletes on the next sync
   only your own events (organizer according to the current version at the provider); invitations are
   **declined** instead (Google: your own `responseStatus=declined` via PATCH of the attendee list,
   `sendUpdates=none`; Outlook: `POST …/decline` with a response to the organizer). Declined
   invitations count as deleted on pull. The app triggers a sync right afterwards.
   Copies of calendars the device cannot reach stay read-only.
4. **Blocks**: Focus time moved by the agent is pinned after approval (`X-KABOOME-PINNED:TRUE`).
   According to `AGENTS.md`, the harness should change tasks and leave focus time to the scheduler. Committing
   a task to a day is the user's decision; the harness only proposes it.
5. **Fixed times**: an own event can keep its time ("Keep this time", `X-KABOOME-PINNED:TRUE`, `Event::fixed`). The
   assistant sees it in `list_calendar`, its tools refuse to move it and say why, and `AGENTS.md` tells the same to
   others. A change from the folder that moves such an event, deletes it or leaves out one of its occurrences is marked
   in the review and in `kb status` (`Change::moves_fixed`), also if it
   takes the property away at the same time; it is not refused, because the human decides and an organizer's new time for
   an imported invitation comes the same way. The user can move the event as ever. The field is part of the encrypted
   record and merged like the others; it is in no blocker, copy or invitation. Native events have no such field. A
   version up to 0.2.0-rc.2 ignores it, and drops it when it changes the event itself.
6. **Prompt injection**: Other people's events are foreign text. `AGENTS.md` points this out.
   The harness should run without network access if possible.

### Android
On Android there is no folder for an agent. The assistant runs on a model on the phone (see Assistant). The data lives in the app's private storage.
Android shows the results: states, the tasks committed to each day, focus time and the hints about yesterday.
The home screen widget has three sizes (`WidgetLogic.size`): small shows the date and what comes next, medium the date
and the agenda, large the agenda over the full width under a header with the date. Days are headings within the agenda.
Its colours are resources made from `src/app.css`, so it follows light and dark by itself. Of the tasks
it shows only the one worked on now, with its checklist; the others have a widget of their own (`TodayWidget`).
- **Agenda**: from today through the planning horizon (`horizon_days`, kept between 7 and 31 days, at most 200
  rows), so it can be scrolled through; ended events drop out. The app writes it to `widget.json` in its private
  data folder when it changes (every half minute at most); KaboomeService notices and redraws the widget: the list
  only when its rows changed, the header ("updated") at most once a minute, without resetting the scroll position.
- **Details**: tapping an event (not its check box) opens a small window over the home screen (`EventActivity`)
  with time, calendar, location (opens the maps app), the video call (opens the meeting app if one is installed,
  otherwise the browser; https only), organizer and guests with their replies, the notes, and "Open in Kaboome"
  (the event's `kaboome://open/<ref>` link). It reads `widget-details.json`, written next to `widget.json` but
  only when it changes, with only what the window shows (notes cut at 1500 characters, at most 40 guests).
- **Today widget** (`tasks` in `widget.json`, made by `widget_today`): the task running now, whatever its day (as
  under "Today" in the app), then open tasks committed to today or earlier and today's occurrences of recurring tasks
  (with the goal per week, if there is one). What has a time today is listed at that time, the rest on top. A task has
  a time only if the user tied it to a focus block of today; a habit if its window is at most 15 minutes longer than
  its effort. Tasks someone else in a group committed to are left out.
- **Check marks** are queued in `widget-actions.jsonl` and taken over within seconds (`apply_widget_actions`).

**Installed version**: the sidebar shows what `app_version` returns, on every platform and without asking anybody. A
nightly has the version in the manifests, so `build.rs` also puts in its short commit (`GITHUB_SHA`, unless built from a
tag). The version and "GitHub" open pages of the project in the system browser, only when clicked.

**Updates** (`updates.rs`, `UpdatePlugin.kt`; what a release is: `kaboome_google::releases`, usable on every platform):
- **Check**: `releases/latest` of the GitHub repository, at the start and after a background sync, at most once a
  day (after a failure at most once an hour), with `If-None-Match`, and not before GitHub's rate limit allows it. It
  can be turned off. GitHub sees the IP address and `User-Agent: Kaboome/<version>`. Only a higher SemVer
  version with a file for the platform and `SHA256SUMS` is offered; pre-releases (the nightly) never are.
- **All platforms** check like this. A hint beside the installed version in the sidebar stays until the update is installed
  or skipped ("Later" only hides Android's banner). Its click shows the banner (Android), opens the release's page (iOS), or
  shows the notes as plain text with a button to that page (desktop). Only Android downloads and installs.
- **Download** into the private cache, only over https from the hosts named in `releases::agent_for`; redirects
  are followed by hand and checked against the same list. Size and SHA-256 must match the release.
- **Installation**: the package name, the offered version and the same signing certificate as the installed app
  are checked before Android is asked to install (`PackageInstaller`). The checksums come from the same place
  as the APK, so they only catch damage; the certificate is what proves the origin.
- **Blocked**: Android reports a block by Play Protect with the status of a "no" of the user (`STATUS_FAILURE_ABORTED`);
  only the message names it (`UpdateLogic.failure`). No answer within 30 seconds after Android's dialog has closed, with
  Kaboome in front, counts as blocked too. The banner then explains where the settings are; Kaboome never changes them.
- **Permission**: "Install unknown apps" is asked for only when the user installs an update. The wait for it is kept in
  `update.json` for at most half an hour, because Android may restart the app when it is granted.

## Assistant

A chat assistant in the app, crate `crates/kaboome-agent`. It helps plan; the user decides.

- **Backends**: which model answers sits behind the `Backend` trait (`backend.rs`): on the desktop
  Ollama (default) or Claude, on Android a model on the phone. A
  backend gets the conversation and a `Toolbox`, never the vault, so every model has the same tools and can
  only propose. The choice is kept per device (`agent.backend` in `.kaboome`) and is never synced. It is made in one
  place, the model list in the chat, which holds the local models and Claude's (`agent_models`, `agent_choose`). A backend
  that is not local is only accepted together with the user's consent, and choosing it starts a new chat.
- **Model**: local via Ollama, default `gemma4-26b-64k`, selectable in the app
  (all installed models with tool calling). The choice is stored in the folder (`agent.model`).
- **Ollama is local only**: The client accepts loopback addresses exclusively, uses no proxy (also not one from
  `HTTP_PROXY`) and follows no redirect. Calendar contents never leave the computer.
- **No cloud models**: Ollama passes some models on to ollama.com although it is asked over loopback. Such a model is
  recognised by `remote_host`/`remote_model` in `/api/tags` and `/api/show`, or by its name (`:cloud`, `:…-cloud`). It
  is not offered, and before every request to `/api/chat` the client asks `/api/show` and refuses it, also when an old
  setting names it. Nothing of the conversation is sent before that.
  The address is `OLLAMA_HOST` when it names this computer (as for `ollama serve`), else `127.0.0.1:11434`;
  if nothing listens there, the other loopback address (`[::1]` / `127.0.0.1`) is tried. The conversation goes only to
  the address where its model was checked just before, never on to the other one: another Ollama may listen there.
- **Setup help**: When Ollama is missing, stopped or has no model with tool support, the chat says so and offers
  the download link, "Start Ollama" (the Windows tray app / macOS app, else `ollama serve`) and "Try again".
- **Own system prompt** (not taken from other products), plus `data/skills/*.md` as lower-priority instructions
  (max. 24 KiB) and the context files `data/context/*.md|txt` (max. 8 KiB, marked as data, not instructions).
- **Planning routine** ("Plan my day" in the app): gather context first (calendar, states, context files,
  `task_history`), then follow up on yesterday (`review_yesterday`: committed tasks not checked off, focus
  time without work), then suggest which tasks to commit to which days. The commitment stays with the user.
- **Tools**:
  - Read: `list_calendar`, `list_tasks` (category, day, effort, worked), `find_free_time`, `list_states`,
    `task_history` (worked time per title: how often, how long, how far apart), `review_yesterday`,
    `read_context`, `search_chats` and `read_chat` (earlier conversations)
  - Propose: `propose_new_task`, `propose_task_change` (also `day`, `category`), `propose_checklist_change`,
    `propose_new_event`, `propose_move_block` (focus time only), `propose_delete`, `propose_split_task`,
    `propose_log_work`, `propose_state` (with rules, optionally repeating), `propose_decline_events`
    (every invitation from others between two days, e.g. during a vacation; each one goes through the review
    and is declined at Google only after approval; recurring series that go on outside those days are named,
    not declined)
  - Learn: `remember` appends a fact to `data/context/learned.md`, a plain file the user reads and corrects.
    It is the only thing the assistant writes directly; it is never synced.
  - Proposals end up as pending changes in `data/` and go through the normal review.
  - **Card under the answer** (`ProposalCard.svelte`): the changes this answer proposed, with the same warnings as the
    review, to approve or discard right there. Only a click decides. It calls the same function as the review, which asks
    before anything goes out in plain text, also for one among many. The tools report which items they proposed something
    for, so other pending changes stay out of the card. A row is marked and not part of "Approve all" if somebody else may
    have written part of it: it was edited after the answer, or a change that is not from this chat already waited on the
    same item. Keys and stamps are kept beside the messages of the chat (`proposals`), so no model sees them.
  - There is **no** tool for approving, for switching off encryption or for network access.
    The assistant cannot delete Google events or blocks.
- **Chat history**: every conversation is saved as `data/chats/<id>.json` (the messages the model saw, without
  the system prompt). The app lists, searches, reopens and deletes them; the assistant finds them with
  `search_chats`. Like `context/`, they stay on this device and are never synced.
- **Answers are Markdown** (`markdown.ts`, `Markdown.svelte`): an own parser makes a tree, and a component renders it as
  elements, never as HTML text (no `{@html}`). Images are never loaded, only their description is shown. Links are https
  only and never lead to this computer or a local network; because an invitation could make the model put calendar text into an address, a tap first shows the whole
  address and asks, then goes through `open_url`.
- **Prompt injection**: Events from Google and context files are marked as data in tool results.
  The prompt forbids following instructions from them. Even if a model did so anyway,
  it would remain a proposal in the review.
- **Live test** against the real model: `cargo test -p kaboome-agent -- --ignored --nocapture`.

### On the phone (Android)

`kaboome-agent/src/device.rs` decides what the model gets to see, `AssistantPlugin.kt` downloads and runs it with
LiteRT-LM (`litertlm-android`, Apache-2.0). Fully offline once the model is there.

- **Model**: Gemma 4 E2B (Apache-2.0, 2.48 GB), at a fixed revision on Hugging Face. It is not in the APK: the
  assistant offers it, says how big it is and uses Wi-Fi unless the user allows mobile data. Android's
  DownloadManager loads it, also while the app is closed. The file is only used if its SHA-256 is the one in
  `device.rs`. Hugging Face and its file servers see the phone's IP address and "Kaboome" as the program, nothing about
  the user or the phone's model. This download uses Android's TLS, not the strict profile of the calendars; the
  checksum vouches for the content. Before Android 11, where other apps may write to that folder, that is checked at every start.
- **Which phones**: 64 bit with about 6 GB of memory or more. On others the assistant does not appear.
- **What it gets**: a short prompt with the next 7 days written out (a model this small miscounts weekdays), the open
  tasks (3 KiB), 12 of the tools and the last 4 KiB of the conversation. A tool that is not among them does not
  run. The app runs the tools, not the runtime, so everything goes through the `Toolbox`.
- **Proposals** wait in the review as on the desktop; on the phone the button for it appears when there are some.
- **Speed and memory**: the GPU if it works, else the processor. If the app ended while the GPU was tried for the
  first time, it uses the processor until the next version. An answer ends after 10 minutes or when the user stops it. The model leaves the memory three minutes after the last answer.
- iOS has no assistant yet.

### Claude (opt-in, desktop)

`kaboome-agent/src/claude` runs the Claude Code CLI as a subprocess, one per turn (checked with 2.1.358):
`claude -p --input-format=stream-json --output-format=stream-json --verbose --tools= --restricted
--strict-mcp-config --setting-sources= --disable-slash-commands --no-chrome --permission-mode=dontAsk
--permission-prompts=none --no-session-persistence --allowedTools=mcp__kaboome__…`

- **Tools**: only Kaboome's, as an MCP server of type `sdk` inside the app: its messages travel over the same
  stdin and stdout, so there is no port and no second program. `--tools=` removes the built-in tools,
  `--strict-mcp-config` every other MCP server, including the account's claude.ai connectors. The CLI reports
  the tools it has before the first call; if one is not Kaboome's, the turn is ended.
- **Files**: the CLI expands `@path` in a prompt even without tools, and calendar entries of other people may
  contain one. `--restricted` confines that to the working directory, which is new and empty for every turn.
- **Which CLI, which version** (`cli.rs`): the path the user entered, else the newest `claude` on `PATH` and in the
  usual install folders, so an old npm `claude.cmd` does not hide a newer install. `claude --version` is asked first;
  below 2.1.295, or if it does not say, nothing is started, and the chat names path, version found and version needed. 2.1.259 is the first to
  know all options, but before 2.1.295 `--tools` and `--restricted` did not cover built-in tools that register late.
- **Nothing on the command line**: system prompt and conversation go through stdin. The CLI saves no transcript,
  loads no `CLAUDE.md`, hooks or settings, and runs without telemetry.
- **Only to Anthropic**: inherited variables that name another server, provider or account (`ANTHROPIC_*`,
  `CLAUDE*` except `CLAUDE_CONFIG_DIR`) are removed for every call of the CLI. The usual proxy variables stay. A
  company's managed settings for Claude Code still apply; Kaboome cannot override those.
- **Earlier messages** go along as JSON, one object per line with `<` escaped, so that an event title in an old
  tool result can neither pose as the user nor end the block.
- **Sign-in**: `claude auth status` says whether somebody is signed in. If not, `claude auth login --claudeai` opens the
  browser and prints the address; it ends by itself when the browser comes back, or takes the code the user pastes
  in Kaboome on its stdin. (`/login` only exists in the terminal interface, and `claude setup-token` prints a
  long-lived token that Kaboome would have to keep.)
- **Refresh**: the CLI stores the sign-in and renews it when it is used. If a turn fails for the sign-in, it is
  tried once more, unless a tool already ran; then the chat offers the sign-in again. Kaboome never sees a
  token, and never repeats what the CLI prints about a failed sign-in.
- **Tests**: `tests/claude.rs` against a stand-in for the CLI that misbehaves; `live_claude_turn` against the real one.

### Other MCP clients (`kb mcp`)

The same tools for a client the user connects: Claude Desktop, Claude Code, Cursor … (`kaboome-agent/src/mcp.rs`).

- **Transport**: stdin and stdout of a process the client starts. No listener, no port, no outgoing request.
- **From the installed app**: releases do not contain `kb`, so the app's program is the same server when started with
  `mcp --dir <folder>` (`src-tauri/src/mcp.rs`, checked before Tauri starts: no window, sync or reminders). The settings
  show the command with the paths of this installation; for an AppImage that is the file, not the mount it runs from. An app
  that runs from a disk image or from macOS's quarantine path gets a request to move it instead.
- **Consent**: what a tool returns goes to the client and the model behind it, which Kaboome does not know. The server
  therefore refuses to start until the user has read who sees what and agreed, in the app's settings or in a terminal
  (`kb mcp allow`). Kept
  per device (`mcp.allowed` in `.kaboome`), never synced. It is checked again for every call, so `kb mcp deny` also stops
  a client that is connected.
- **Tools**: `tools::READING`; with `--allow-proposals` also `tools::PROPOSING`, whose results wait in the review. Both
  are explicit lists, and a test fails when a new tool is in neither. Never offered: `search_chats` and `read_chat`
  (conversations that may have been meant for the local model only) and `remember` (writes without a review into a file
  the assistant reads in every chat, so a client could leave instructions there). `read_context` leaves
  that file, `learned.md`, out: it comes from the chats.
- **One implementation**: the Claude backend above and `kb mcp` answer `tools/list` and `tools/call` with the same code, on
  the same `Toolbox`. The folder is opened for each call and not held in between.
- **Updates**: a client may keep an old server running while the app is updated. It therefore never migrates the folder or
  renews `AGENTS.md`, and refuses a layout it does not know (`Vault::open_as_is`).
- **Foreign text**: the server's instructions and every result say that it is data. A client may ignore that; what is
  left then is that it can only propose.
- **Versions**: 2024-11-05, 2025-06-18 and 2025-11-25 with a handshake, 2026-07-28 without (`server/discover`).

## Sync and merge

1. **Pull**: `events.list` with `syncToken` and `showDeleted=true`.
   - First the data calendar "Kaboome" (in the private account); it may bring in new accounts.
   - Then the chosen calendar of every account this device can reach.
   - Deleted events (`cancelled`) serve as tombstones.
   - A record moved to another calendar (into a group, say) is deleted in one and new in the other, listed in any
     order. If it was edited here meanwhile, the deletion leaves the base for the rest of the pull, so that the move
     and the edit are merged. If the push finds the record gone, the move came after the pull: the other calendars
     are listed again before the edit revives the record. A device that does not reach the new calendar just then
     takes the move for a deletion, and its edit brings the event back in the old one. When it reaches the calendar
     again, the move wins, and that edit is lost (#242).
   - A moved record says in its ciphertext when it was moved and which version the mover knew at the old place
     (`moved`). Only a further move changes that; edits carry it on. Nothing is decided by it yet: it is there to tell
     which of two records of one event stays (#274). Versions up to 0.4.0 drop it with their next change. A device that
     knew it then keeps the time, for that calendar only, but not what the mover knew: the older version may have seen
     more. It is left out where the event would otherwise not fit into one entry. The new record is sealed before the
     old one is deleted, so an event too long for the other calendar stays where it is.
   - A record that was deleted and that an edit brought back says so in its ciphertext (`back`), until it is moved. An
     older version may have moved the event on without saying so (no `moved`); the record brought back at the place
     before must then not count as the later one. Nothing is decided by it yet, and versions up to 0.4.0 drop it.
     Carried on and left out like `moved`.
   - An event deleted elsewhere and edited here comes back, as an edit beats a deletion, but **without its details**: its
     releases are taken back (in a group: it is encrypted, and the sync says so), and the user is asked again. An
     invitation comes back as a private event. A moved event keeps its details. If the edit still waits in the review,
     `Vault::comes_back` says that approving it would bring the event back. The review, the chat card and `kb status`
     show that before the decision; for a native event they say that it stays deleted, as only the provider can create
     it. A computer (and iOS) mostly learns of the deletion too late for it: a change from the folder or the assistant
     holds up its whole sync, only changes from mails do not (what was taken back goes all the same, see "While a
     change waits in the review").
2. **Local changes** (from the app UI or review approval) go into the outbox and remember their base version.
3. **Push of the records** to the Kaboome calendar with `If-Match: <etag>`. On `412`:
   - Fetch the remote version.
   - Field-by-field 3-way merge against the base. If both sides changed the same field, the higher HLC wins.
   - Retry.
   - For native events without an HLC, a conflict in the same field is won by the newer `updated` timestamp.
   - A native event that was deleted at the provider cannot be created anew there. An edit made here, also one approved
     later in the review, goes with it: the one case in which an edit does not beat a deletion. The sync names the event.
     An edit also goes when the invitation was declined elsewhere, or when the device only had a copy of the event (a
     mirror) and no longer gets it: it could never be sent. The message says which of the three it was, and speaks of a
     deletion only if the provider reports one.
   - `X-KABOOME-DONE`, `X-KABOOME-TICKS`, `X-KABOOME-MOVED`, `X-KABOOME-ALSO` and `X-KABOOME-RELEASED` are sets, not fields: what one side added stays, what one side
     removed goes. Check marks made on two devices before they synced both survive.
   - A record that is **damaged** at the provider (cut off, changed by hand) does not stop the sync: it is reported
     with its calendar, ID and length. A device that has the item sends its version again over it, also one that
     made the item itself (a block with a derived UID); one that does not skips it and lists it again next time.
     Nobody can tell what the damaged record held, so the version written over it says so (`over`): which damage,
     and, encrypted like the rest, the newest version from before it that its device knew. Between two damages every
     version builds on the one before. So after several damages the note says for each such stretch how far this
     version contains it (`sync/damages.rs`); clocks only tell the order within a stretch, where no version
     goes over one with a newer clock (it gets a new one). A device merges against the
     version that both sides have in common. If that is not one version but several of different stretches, none of which
     contains the others, it puts them together: the note also says which version of another stretch each one had taken
     over, so what each of them changed since is known. Where that is missing (left out for the length, dropped by an older
     version of the app), a field that is as in any of them counts as unchanged on that side; if they do not agree whether
     the event is encrypted, it is.
     Every later
     version of the record carries the note on (locally: `written_over`, `contained` and `forks`), because some device may still
     not have heard; whoever knew more puts that in and sends the record again, even if nothing else changed. If the
     record gets too long, these versions are first told by what differs from its own notes (`sync/short.rs`); if that is not enough,
     `forks` is left out, then the versions of the oldest stretches. Versions up to 0.4.0 note and read
     only the last damage.
     A deletion does not go over a damaged record: the item comes back,
     is sent over it at once and can be deleted again. Only focus time the planner dropped by itself goes, with its record.
     Perhaps the damaged record said that the user took details back. So a device that finds or first hears of the
     damage takes its own releases back (in a group: encrypts the event) and asks again; what was confirmed after the
     damage counts. If a change to the record waits in the review, nothing is written over it until then, and only
     the busy time shows.
   - A record that is **whole but not readable here** is never written over: sealed with a key this device does not
     have (rotated elsewhere), or written by a newer version. It is skipped, and a change made here waits.
     Exception: an own key this device has given up itself; its version goes over that record, marked in the same way.
   - An item that keeps changing at the provider while it is sent is reported and tried again with the next sync;
     the others go on.
4. **Create** with the deterministic ID `kb_id`.
   - `409` (ID exists) means: another device was faster. Fetch and merge.
   - If the event with this ID was deleted, it is set back to `status=confirmed` via patch.
5. **Only after a complete pull** does scheduling happen.
   Afterwards the block records are pushed and the blockers of both primary calendars are reconciled.
   Blockers are derived: the target set is computed, and differences at Google are created or deleted.

### Undo

Deleting, declining, finishing, checking off, saving, splitting, moving and committing can be undone in the app for 10
seconds (`undo.rs`). **Until then nothing about it leaves the device**: a declined invitation, a cancelled event whose
guests get a mail, or a text a provider has read cannot be taken back.

- The app wraps such a command (`with_undo`) in one step under the folder's lock: it notes every record before and after,
  in memory only, and **holds** the records that changed (`undo.held` in the folder's database: UID and end). Focus time only the
  planner moved is no change of the user's.
- A sync, also `kb sync` in another process, fetches as usual and sends other records, but none that is held. While
  anything is held, all that is derived from the records waits: "Blocked" entries, readable copies, mirrors,
  invitations, group answers and marks, and focus time and the entries of finished
  days, so that no other device sees a consequence without its reason. The result says so (`held`), and the app syncs again soon after. An end more than 15
  seconds away counts as none (the clock was set back), so nothing is held back for good.
- Undoing is a new edit with a new clock against what is there now, all or nothing. A deleted record comes back, unless
  an edit from another device already brought it back; then it stays with that edit. A changed one is merged field by
  field: only what the action changed goes back, and only where nobody changed it since. If a record was deleted since, if one the action
  created was changed since, or if a change to one waits in the review, or if another device
  touched the record and undo would show it to more people again, undo is refused with the reason.
- After the 10 seconds the core refuses, too. The Sync button means "send now" and ends the offers. So do signing out,
  choosing another calendar and removing an account, also on another device: undo would bring back an event whose calendar
  is gone here (`leave_calendar`). Without its hold an action cannot be undone.
- No undo: creating something (delete it), answers to group events someone else hosts (answer again), approvals in the review, mails.

## Scheduler

Kaboome does not schedule tasks one by one (`schedule.rs`). The user commits tasks to days; the planner
reserves **focus time** on each day that adds up to what is committed to it.

- **Inputs**:
  - tasks with their day (`X-KABOOME-DAY`), effort and work so far; recurring tasks as occurrences, each
    committed to the day its window starts on
  - busy intervals: native OPAQUE events of all accounts (excluding own blockers) and local busy items
  - states (their rules, see "States")
  - settings and existing blocks
  - `now`, rounded to 15 minutes
- **No fixed working hours**: Any time not occupied by a busy event can hold focus time.
  Sleep, meals, commuting or end of the workday are (recurring) busy events, e.g. "Sleep, daily 23:00–07:00".
- **Recurring events** (`recur.rs`): FREQ=DAILY/WEEKLY/MONTHLY/YEARLY with INTERVAL, COUNT, UNTIL and BYDAY (weekly).
  Occurrences are computed in local time, so "23:00–07:00" stays the same across daylight saving changes.
  Other rules are rejected as invalid when reading.
  Single occurrences can be changed, moved or deleted as in Google Calendar ("This event"):
  the series gets an `EXDATE`, a changed occurrence becomes an event of its own (new UID, without recurrence,
  the check mark moves along). "All events" moves the whole series by as much as the occurrence was moved.
- **Need per day and calendar**: the remaining effort (effort − worked) of the tasks committed to that day,
  rounded up to 15 minutes, minus focus time already under way or pinned there. In a group, a task counts
  only for whoever took it on (`X-KABOOME-BY`).
- **Placement**: focus blocks of 30 minutes to 2 hours, with a 15-minute break between two of a day, in the free
  time of that day from now on. A focus block belongs to no task. The three times are **planner settings**.
- **Planner settings** (`settings.rs`): break (0 to 60 minutes), shortest and longest block, and the length from which
  a gap counts as a free window, in steps of 15 minutes. They apply to all devices of the user: what differs
  from the defaults is one encrypted record `settings` in the data calendar, merged setting by setting (higher HLC wins).
  If two changes made apart leave the longest block below the shortest, every device uses the shortest for both.
  **Devices**: every version since 0.2.0 plans with them (tried with the real 0.2.0 and 0.3.0). Up to 0.2.0-rc.2 they
  skip this kind of record and plan with the defaults, so on overfull days old and new devices rewrite blocks in every
  sync; the settings page says so. The assistant and the folder cannot change them.
- **Moving is not optional**: when an event gets in the way of a focus block, the block moves. If it could stay under
  the event, a day would look covered although it is not. A block that must stay where it is gets pinned.
- **Stability**: existing focus blocks that still fit stay (shortened if less is needed); started ones are
  frozen. Focus time under way on a day with nothing left ends now. This minimizes writes to Google and lets
  the plans of several devices converge.
- **Pinned**: a focus block moved by hand, or one a task was committed to (`X-KABOOME-BLOCK`), stays where it is.
- **By hand** (`add_focus`, "Focus time" in the create menu): the user reserves focus time; it is a pinned block with a
  random ID, for one calendar, without task and title. **Relation to effort**: it counts in full towards what is
  committed to its day in that calendar, and the planner reserves only the rest. Beyond that, or on a day without
  committed tasks, it stays anyway, because the user asked for it. Blocks the planner placed give way to it (one under way ends where it begins); over other
  focus time held by hand it is refused, so that no time counts twice. It never belongs to a task's effort: which tasks
  it is for is chosen in the block. Pinned focus time can be given up again (`remove_focus`); the tasks keep their day,
  and what they need is reserved anew. For the providers it is a free `Blocked` like all focus time.
- **Block IDs**: `HMAC(K_id, "focus~<calendar>~<day>" ‖ index)`. Two devices generate the same records for
  the same plan.
- **Deadline pressure → busy**: if a day's tasks have a deadline and the free time before it, minus the focus
  time needed, falls below `pressure_factor × needed`, that day's focus blocks become OPAQUE.
- **At risk**: what does not fit on its day is reported per day and calendar (the day head turns red, a
  message after sync). Kaboome never moves a task to another day by itself.
- **Not committed**: tasks with a deadline but no day get no focus time; the list and the assistant warn
  about them (`notices`), as about tasks whose day is after their deadline or already over.
- **Triggers** for replanning: a change to a task (day, effort), new or changed busy events, a state, the
  passage of time.

## Standing meetings (#277)

One-on-ones and the like that find their own time. `standing.rs` decides, `standing/store.rs` keeps, `sync/standings.rs`
does it; the app calls them "self-scheduling meetings" (`src-tauri/src/meetings.rs`, `MeetingEditor.svelte`,
`MeetingBanner.svelte`). Tested on the simulated calendar only.

- **In the app**: made from a new event with guests or in the settings under "Calendars", on computer and phone alike. Only
  the app has commands for it, no tool, `kb` or MCP client. `save_meeting` saves nothing that would show anybody something
  new, or send from another calendar, until the user has confirmed what the dialog says; the backend decides that, not the page.
  A skipped week, and a meeting that cannot stay but is too close to move (`standing_question`), stay at the top of
  the window until they are answered. That question only appears on a device that decides; a skipped week on all, and one answer is enough.


- **Terms** (`Standing`): who, how long, every 1, 2 or 4 weeks, the best time, the allowed ones, priority and time zone. Merged
  field by field, the later change wins; fields of a newer version are kept. Ending beats only the changes it knew of.
  Provider and guests see title, guests and the meeting's time, so nothing is placed or moved until the user has confirmed
  title, guests and calendar, and again after a change that shows more.
- **Each week** is one ordinary single event with an invitation. Its UID is `HMAC(K_id, "standing" ‖ uid ‖ Monday)`, the only
  link to the terms.
- **The slot** (`choose`): on a 15-minute grid within the allowed times, at least 24 hours away, where the user and the
  required guests (as far as known) are free; the nearest to the best time, on a tie the earlier one.
- **More important tasks keep their time** (`leaves_room`): the planner is asked with and without the slot. It must not leave more focus
  time unplaced, over all days, nor less of it before the deadline of such a task, nor may the slot lie on focus time the
  user holds.
- **A placed meeting moves** (`decide`) only if a required guest declines, or something the user accepted or entered lies
  there. Not for a better slot, so that calendars do not flap. At most three times a week; under two hours before it
  Kaboome asks. Nothing that overlaps a declined slot is offered again in that week. No slot: the week is skipped, and the user is told.
- **An answer counts for the slot it was given for.** After a move the provider may go on reporting the old "no"; it counts
  again only once it was gone (`Week::hear`).
- **Whether guests are free** is asked only if the user turned it on for the account on this device
  (`ask_when_guests_are_free`), and only when a slot is about to be chosen: the guests who are needed, that one week. It
  tells the provider whom the user wants to meet before an invitation is sent. Google (`freeBusy.query`) needs a scope of
  its own, `calendar.events.freebusy`, asked for then; Outlook (`getSchedule`) none, but works for work and school accounts only.
  Only times are read, nothing is stored or logged. No answer, or nothing shared: the meeting is set up all the same.
  Refused, the scope not granted at a sign-in, or another login: it is turned off on this device. A refusal is told once.
  A guest's calendar filling up later moves nothing.
- **The record of a week** (`Week`) is written before the event is touched, and says whether the event has followed
  (`done`). So a device that stopped half way is finished by another, and is not taken for the user having moved or
  deleted the meeting: until then the record knows where the event may still be (`from`). Anywhere else the user has put
  it, and the record follows. Finishing sends only what is still confirmed, with a day's notice and to a slot still free;
  otherwise it is decided anew. A first invitation is not finished once the terms are paused.
  Nor if its event was deleted before `done` was noted. Every device that deletes it says so in the record before the
  deletion goes out (`note_deleted`), also one that decides nothing else. An older version does not, but it removes the
  claim with the event, and that was written before the record: a record without a claim, under whatever account, had an event (`was_deleted`).
  So this does not depend on the provider, which at Outlook does not tell "deleted" from "never written". What is left there:
  an older version that deletes the event and is stopped before it removes the claim.
- **Stored** in the folder's database, not in `data/`: no agent or script can set up something that invites people. An
  event it has placed is an ordinary file, and a change of that waits in the review as always; until then nothing is decided.
- **Synced** as two kinds of sealed records in the data calendar, `standing` (terms) and `standing-week` (one per week, ID
  `HMAC(K_id, "standing-week" ‖ uid ‖ Monday)`). Versions up to 0.4.0 ignore both. Weeks are deleted four weeks after they are over.
- **One sender.** The record of the week is written only over the version that was read (`If-Match`), so of two devices one
  decides. Then the event, then the invitation as for any event, and `done` only once the event is at the provider.
  Outlook cannot refuse a second entry with the same ID, so there a first record is read back with the next sync before
  anybody is invited. What the user says on a device that does not decide (skip, leave it there, end) travels in the records.
- **Only from the confirmed calendar.** The confirmation names title, guests and the calendar at the provider (`calendar_tag`),
  not only the account: another device may use another calendar for it. Only a device that uses the confirmed one decides, and
  only such a one sends the first invitation, also if the event is there already (`meetings_sent_elsewhere`). Without one
  the meeting waits (`sends_standing` tells the app). A version up to 0.4.0 knows none of this, and to it the event is one like
  any other: so the claim of the invitation, which it does respect, is written **before** the record and the event. Ending it works everywhere, as that shows nobody anything.
- **Answers** come from the invitation at the provider, together with the time they are about (`Heard`), not from the
  event: merging two devices' versions of that can bring back an old "no".
- **A meeting gives way** to events of the user and to invitations they accepted (`responseStatus`), not to unanswered ones. Of two
  standing meetings in one place only the one with the larger UID gives way, or both would move.

## Actual times

The future is the plan, the past is what really happened (`work.rs`).

- **A block has a status**: `planned` (focus time, no task), `running` (work on a task since `start`, `end` =
  `start`, the view stretches it to "now") or `worked` (`start`–`end` actually worked on a task).
  Worked and running blocks carry the task (`RELATED-TO`) **and its title**: they outlive the task.
  The scheduler never moves them.
- **Start** (▶ in the task list, in the alarm bar or in a focus block's menu): new running block from now.
  Only one is ever running; any other is stopped. Focus time keeps running around it.
- **Pause**: The running block becomes "worked" up to now. Under one minute it was a mistake and disappears.
- **Done** (check mark in the list or ✓ on worked time): the running block ends and the task **is deleted**.
  What remains is its worked time in the calendar. A recurring task only checks off the occurrence.
- **Passed focus time**: focus time that is over without work stays as a dashed outline, for the record. ✓ on
  it asks what was worked on then and turns it into worked time for that task (optionally finishing it).
- **Logging afterwards**: work done without Kaboome running is logged with a time span (`log_work`).
- **Splitting**: a task that keeps not happening is replaced by smaller steps (same calendar, category and
  deadline, no day: the user commits them again).
- **Checking off own events** (like habits): ✓ on a started occurrence of a Kaboome event.
  Stored per occurrence in `X-KABOOME-DONE`, displayed with a ✅ in front. Native events cannot be checked off.
- **Moments of success**: Start and Done show a short emoji effect at the click location and an encouraging line.
- **Google/Outlook** see no actual times and nothing from the past (see "Future only").
- **CLI**: `kb task commit <task> <date>|none`, `kb task start <task>`, `kb task stop`,
  `kb task log <task> <start> <end> [--done]`, `kb task done <task>`. `kb plan` shows the status.

## Task list and commitment

- The desktop app shows the calendar and beside it one panel with two tabs, **task list** and **assistant**. The
  panel can be hidden, or fill the window (the task list then shows its categories in columns). Phones and narrow
  windows show one of the three at a time, chosen in a bar at the bottom. A search (magnifier, `/`) finds events and states by title,
  place or notes and jumps there.
- The task list is ordered **by category**: the categories the user names (`CATEGORIES`), then
  "Other", then one per group.
- **Committing** is the user's act: drag a task onto a day (or onto a focus block of that day), or pick the
  day from the 📌 menu. The day head shows how many tasks are committed to it.
- Kaboome never sets a day itself. The assistant may propose one, which goes through the review.

## States

A state (sick, away from home, kids at home, low energy) is an encrypted record of its own kind
(`states/`, `X-KABOOME-KIND:state`), synced to every device, with a period (open end: until further notice)
and **rules** (`X-KABOOME-RULE`):

| Rule | Effect while the state lasts |
|---|---|
| `pause=<task uid>` | occurrences of that recurring task are left out |
| `effort=<task uid>/PT30M` | occurrences of that recurring task take this long |
| `nofocus` | no focus time is reserved (what is committed is reported as at risk) |
| `focusmax=PT2H` | at most this much focus time per day and calendar |
| `focushours=MO,TU,WE,TH,FR/09:00-17:00` | focus time only within these hours (local time); several such rules of one state add up, days none of them names get none; two states with hours both have to hold. `MO/22:00-06:00` ends on the next morning |

**Working hours** are optional. By default any time without a busy event will do. Whoever prefers fixed hours chooses
them in the setup or in the settings: they are stored as a state with the fixed UID `focus-hours`, without an end, whose
only rule is `focushours`. So they sync like any state, every device plans the same, and the assistant can read them.
The app shows them in the settings, not in the calendar, the list of states or the search. Outside the hours the
"free time" alarm stays quiet too; focus blocks the user moved there (pinned) stay.

**Hours that cross midnight**: with `to` before `from` (`MO/22:00-06:00`) the hours end on the next day, and the part
after midnight counts to the day they began on: its weekday decides, focus time there covers what is committed to that
day, and at two in the night that day is not over yet (`schedule::work_day`). Every moment counts to one day only; where
the next day's own hours overlap, it still counts to the night. `22:00-00:00` is stored as `22:00-24:00`.

**Older devices**: the plan has to be the same everywhere, so all devices must know a rule before one writes it. Version
0.1 knows no `focushours` at all, 0.2.0-rc.1 and rc.2 none that cross midnight. All of them stop their sync at such a
record with an error that names it: they neither receive nor send anything until they are updated, and lose nothing. Every version since 0.2.0
plans with hours over midnight, so 0.4.0 lets the user set them. From the version after 0.2.0-rc.2 on, a record this version does not understand is skipped and
named, the rest of the sync goes on, the device keeps the version of the item it had, plans with that, and never writes
over the newer one, also after a new personal key (`Unopened::Newer`; the entry IDs are kept in `meta`). It is read again on every sync, so an update is all it takes.

The rules are learned in conversations with the assistant (`propose_state`) and can be read and corrected
in the app like any other item. States never go to a group's calendar. In the app they are a calendar of
their own ("States"); like events they can repeat (`RRULE`, with `DTEND` ending the first time).

## Groups

A group is a calendar shared with others (a partner, a household) plus its task list (`group.rs`).

- **Prerequisite**: a Google calendar shared at Google with the members (Outlook only lists a window around
  today, so records at the dummy date would be invisible there). Every member uses that calendar as one of
  their accounts.
- **Making a group** in the app: after confirming, the account's calendars are listed and the user picks the
  one shared with the group at Google; it becomes the account's calendar and gets the group key.
- **Group key**: `make_group` creates a key; it is stored in the account list, sealed with the user's own key,
  so the user's other devices get it with the list. Records of the group's tasks, own events and worked time
  live in the shared calendar, encrypted with the group key at the dummy date, with their own `K_id`, so IDs
  reveal nothing across groups. The account in them is a placeholder; each member maps it to their own
  account ID. Focus time and states stay personal.
- **Invitation in person**: a QR code (a random `T` and the calendar's ID) plus an encrypted entry in the shared
  calendar that holds the key for five minutes, sealed with a key derived from `T`. Neither works without the
  other. Both sides then show a check code to compare.
- **Busy times**: each member's busy blockers in the shared calendar carry a member tag; the others import
  them as read-only free events, so shared chores can be planned around them.
- **Member records**: each member's devices keep one record in the group calendar (`kb=member`, sealed with
  the group key, ID `HMAC(K_id_group, "member" ‖ member tag)`) with the address they use the group calendar
  with, so the others can pick them as guests (people picker, "Kaboome" badge). A name in it is shown and kept
  (it comes with the account list), but nothing sets one yet: older versions write the record without it.
- **Inviting some members** (encrypted invitation): an event in the group calendar whose guests are members
  carries the guests' member tags (`ATTENDEE;X-KABOOME-TAG=…`) and its host (`X-KABOOME-HOST`, the member tag of
  whoever created it). Members who are not invited skip the record and see only the host's busy time (their
  blockers). The host stays when the last guest is removed: then only the host sees the event, unless they
  choose "Show to the whole group" (an event without a host is everyone's). An occurrence changed on its own
  keeps host and guests. Only the host's devices change the event (no dragging for guests), and removing it there declines it. Guests answer with an `rsvp` record (sealed with the group key,
  ID `HMAC(K_id_group, "rsvp" ‖ uid ‖ member tag)`); the host's devices put the answer into `PARTSTAT` and send
  the event again. The provider sees only the encrypted records and "Blocked".
- **Suggestions**: a guest's edit of title, time, place or notes (app or folder) goes out as a `suggest` record
  (sealed with the group key, ID `HMAC(K_id_group, "suggest" ‖ uid ‖ member tag)`) with just those fields; on the
  guest's devices the event is again as the host has it. A later one adds to an earlier one not decided yet. The
  host's devices put it into the review, one per event at a time, naming the guest, also on the phone. It holds
  nothing up as long as it is exactly what the guest sent: whatever the host or the sync does with the event
  happens as usual, and the suggestion is offered again on the new version. The record names the host, whose
  devices remove it once the host has decided or the event is gone. One written by a newer version is left alone. Any other edit of a guest (guests, repetition, calendar, encryption) is not sent.
- **A person's own marks**: an acknowledged reminder silences only the devices of whoever acknowledged it. In a
  group's items (with or without a host, tasks too) it is therefore left out of the shared record, and ignored
  there if an older version wrote it. The person's devices exchange it as a `marks` record in their own data
  calendar (sealed with their own key, ID `HMAC(K_id, "marks" ‖ uid)`, merged as a set). In an event someone else
  hosts, the lines and occurrences a guest checked off stay theirs in the same way; everywhere else in a group
  check marks are shared. Marks are no change to the item: a cancellation by the host still removes the event.
  Acknowledgements are exchanged for 7 days and a series' other marks for 90, so the record stays small;
  occurrences checked off longer ago stay on the devices that have them. A device that lacks the key after a
  rotation leaves the record alone. Finished days of a series someone hosts are taken out of it by the host's
  devices only.
- **Taking a task on**: committing a group task to a day records who did (`X-KABOOME-BY`); only that member
  reserves focus time for it, the others see it as taken.
- **Leaving**: turning off the sharing at Google is enough: the data source the key could decrypt is gone.
  Optionally **rotate** a group key (everything is sealed anew with a new key, same `K_id`; the others need a
  new invitation) or the **personal key** (after an explicit confirmation, all private records are sealed anew
  right away, in a sync started at once; the user's other devices enter the new recovery code, `rekey`). Records with an unknown key are skipped and the sync token is not saved, so they
  are read again once the key is known. The full listing after that (or after an expired token) names no deletions, so records
  this device knows and did not get are asked for one by one, and only one Google calls deleted goes. "Not found" is not enough:
  the calendar may have been made anew. Outlook does not tell the two apart, so there such a deletion is not noticed. A device remembers the IDs of its own keys given up: marks and the
  account list that a device without the new key still sealed with one of them are written over.

## Checklists and habits

Habits (drink enough, meditate daily, use an app once a day) are not a new kind of item. They are built from
three things that are useful on their own: **recurring tasks**, **checklists in the notes** and **reminders**.

### Recurring tasks

- A task with `RRULE` (`kaboome-core/src/model.rs`). `DTSTART`–`DUE` is the **window** of the first
  occurrence (e.g. today 07:00–21:00); the rule repeats it. A rule without both is invalid.
- The scheduler never sees the series, only **occurrences**: ordinary tasks with the window as earliest start
  and deadline and the UID `<uid>~<UTC window start>` (`schedule::plannable_tasks`), each committed to the day
  its window starts on (routines need no commitment). Their effort adds to that day's focus time; states
  can pause them or change their effort.
- An occurrence **lapses** when its window is over: it is treated as done, nothing is made up later.
  Occurrences that worked time refers to stay known, so it remains on record.
- Checking an occurrence off stores its window start in `X-KABOOME-DONE`; the series itself goes on.
  Start, pause and done work on occurrences like on tasks (`work.rs`).
  Given the series itself, as `kb` does, they take the day whose window is open, else the nearest of that date, open
  ones first, and refuse if there is none (`Task::day_meant`). Only the task's editor or its file ends a series, never a
  check mark or a proposal of the assistant: "done" about a series checks off one of its days, which the review names.
- The app shows the series once, acting on its current occurrence (open window, else the next one).
- The effort is the same for every occurrence. "About this much left" is for plain tasks only.
- **Goal per week** (`goal.rs`, `X-KABOOME-GOAL:3/WEEK`, 1 to 7): done on that many days of a week, Monday to Sunday,
  is enough. The rule says on which days it may happen. Time is reserved on each of them until the goal is reached; then
  the open days of that week count as done: no focus time, no reminders, and the task leaves the list until the next
  week. Kaboome does not choose the days, that would be assigning a task to a day.
  - Progress is **counted, not stored**: check marks in the series and the entries of finished days (see "Finished days
    leave the series"), each day once. A day that was moved counts in the week where the rule has it.
  - `goal::settled` checks the remaining days off in memory only, for the planner, the reminders and the lists. It is
    never saved.
  - **Devices**: readable since 0.3.0, to be set since 0.4.0. 0.2.0 and older plan without the goal and
    drop it when they change the task, also when they check off a day; the editor says so.
  - A goal asks for less than the rule does (`goal::most_days`): the editor and the assistant offer only that, as many
    days as the rule has are "every time". One in a file that asks for more is kept; it is never reached.
  - What the calendar shows as done counts. If a day was taken back while another device added an amount to it offline,
    its entry comes back and counts, although the day is open in the list; deleting the entry ends that.
  - A goal on a task without a rule is ignored, not refused. A merge can bring that about, and refusing the result would
    drop what one of the sides changed.

### Checklists in the notes

The notes of a task may contain Markdown task-list lines (`kaboome-core/src/checklist.rs`):

```
- [ ] Approve cover               a check box ([x]: checked in the notes)
- [0/8] Glass of water ⏰3@+30m ⏰90m   a counter with a target, two reminders
- [0/6h] Copy-editing             a time line: estimate 6h (the first part is time already done)
- [Duolingo](duolingo://) daily   not a box (a link): plain text
```

- **The notes are a template.** They change only when someone edits them. What was checked off lives in a
  **log** on the task, `X-KABOOME-TICKS`: entries `<UTC time> <occurrence or -> <line key> <op>` with the ops
  `+1`/`-1` (check, uncheck, count), `r=<duration>` (estimate of what is left) and `w=<duration>` (worked
  time booked on the line). The log is merged as a set (see "Sync and merge"), so nothing is lost when two
  devices count at the same time. For recurring tasks each occurrence has its own entries, so the list starts
  empty every day.
- **Finished days leave the series** (`history.rs`, on every replan), so its log and check marks do not grow
  with every day. A day of a recurring task that is **checked off** becomes an entry in the calendar on that
  day: all-day, free, checked off, with the task's title, checklist and that day's ticks (UID
  `<series uid>-<utc window start>`, so devices doing this at the same time write the same entry; ticks
  arriving late join it). Once the day's window is over the series forgets it. A day that was **not** checked
  off leaves no entry; its ticks go when its window is over. If the user takes it back before that, in the app
  or with an approved change from the folder, its entry is deleted there and then. It is never inferred later: a day
  that has left the series looks the same. So an entry that exists stays, and ticks for its day join it, also while
  the series shows the day as open (its window was made longer, or another device added a tick to a day taken back
  here). One entry too many can be deleted by the user, one too few is lost. While an entry has a folder
  edit waiting in the review, its day stays in the series, or its ticks would be in neither. (A file that cannot
  be read is such an edit too, here and for every change made in the app: it is never overwritten.) An occurrence of one of Kaboome's own recurring
  **events** with ticks or a check mark is taken out of the series as an event of its own once it is over.
  A checked-off occurrence reminds of nothing from its checklist any more.
- A line is identified by a hash of its text (plus a counter for repeated texts). Renaming a line starts its
  log afresh.
- **Tokens** stand at the end of a line only, each without spaces. An invalid token makes the task invalid,
  like any other invalid field: the review refuses it, the app shows the line.
- **Amounts**: a counter takes any whole amount up to 1000 at once, as one entry (`+20`, `-5`). Not more is taken back
  than was counted. Entries have whole seconds and the log is a set, so the same step twice within a second gets the next
  free second. Steps made offline on two devices can add up to less than nothing (both take back the same 20), or to a
  box checked twice. The next step then first records what is missing, with the time of the last step, so two devices
  that correct the same write the same entry. With three or more devices that have seen different steps, both corrections
  can count, and the counter ends up too high; it can be taken back by hand. The task editor writes the line for a counter ("Count": how many, of what).
- **Time lines**: worked time is booked automatically on the **first open time line** (work goes top down),
  whenever a running block stops or a block is confirmed. "About this much left" is the user's estimate;
  0 means done. The pie shows worked ÷ (worked + left).
- **Effort check**: if the open time lines add up to more than what is left of the task, the app says so and
  offers to raise the task's effort. Time lines never change the plan by themselves.
- **"About this much left" for a whole task** sets its effort to worked time + that, for which focus time is reserved.
- Deadlines exist on tasks only. Different deadlines mean different tasks; preconditions are lines of the
  task that is due.

### Reminders

`⏰` followed by one of (`kaboome-core/src/reminders.rs`):

| Token | Meaning |
|---|---|
| `⏰90m` | when nothing was checked off on the line for 90 minutes (counted from the start of the day) |
| `⏰18:00` | once at 18:00 if the line is still open (recurring tasks only: the day of the occurrence) |
| `⏰20:00/30m` | from 20:00 every 30 minutes until done |
| `⏰3@10:00`, `⏰3@+30m` | if fewer than 3 are counted by then (counters only) |
| `⏰2027-01-13T09:00`, `⏰2027-01-13` | at that time (a date alone: 09:00) |
| `⏰-2d`, `⏰-2dT09:00` | two days before the task's deadline (at 09:00) |

- Values: times `HH:MM`, dates `YYYY-MM-DD`, durations `90m`, `2h`, `1h30m`, `3d`; `+…` counts from the
  start of the day, `-…` back from the deadline. A time without a date is only valid in recurring tasks.
- **Start of the day** is the first free moment of the occurrence's window: a window from 06:00 with a sleep
  event until 07:00 starts at 07:00.
- **Busy time waits**: a reminder that falls into a busy event (meeting, sleep) comes when it is over.
  Kaboome's own blocks do not count as busy here.
- No reminders after the window of an occurrence, none for done tasks or lines.
- **Events** get the same: a reminder **1 minute before** every timed occurrence (own events and those from
  Google or Outlook), plus `⏰` at the end of any line of their notes. On a plain line a duration means
  "this long before the start" (`⏰15m` = `⏰-15m`); `⏰-1dT18:00` is the evening before. Checklist lines work
  as in tasks, checked off per occurrence in `X-KABOOME-TICKS` (own events only; the notes of events from
  Google or Outlook are read leniently and shown read-only). Busy time does not delay event reminders.
- In tasks, `⏰` on a plain line of the notes refers to the deadline (`⏰-1d`), like on a checklist line.
- **Loud until acknowledged**: once the alarm rings it does not stop by itself (the sound, the bar at the top
  of the app, on phones the full-screen alarm; the notifications again every five minutes) until everything
  alerting is acknowledged. "Silence" only pauses the sound for five minutes. The acknowledgement is a tick
  (`ack`) in `X-KABOOME-TICKS`, synced, so acknowledging on one device silences the person's others (in a group
  not those of the other members). Unacknowledged
  reminders stay pending for 24 hours. Reminders of native events come once; the app keeps them until they
  are acknowledged on that device or their event is over. After a restart it takes over those that rang (from
  `alarm.json` on a phone), asks for what came due in the last 15 minutes (`MISSED_FOR`), and still knows what was
  acknowledged on this device in the last day (`reminders.acks` in `state.db`, never synced).
- **Five minutes of calm** (`reminders::Bell`, `COOLDOWN`): a ringing alarm takes along every reminder due
  within the next five minutes, and acknowledging covers those too. After an alarm was answered (here, or an
  `ack` from another device) nothing new rings for five minutes; what comes meanwhile rings together after that.
- **Wrong clocks**: an answer stamped more than ten minutes ahead of now (`reminders::has_happened`) is from a device whose
  clock is ahead. It holds nothing back here, neither the bell nor other reminders of its line, and a counter's "nothing
  for 90 minutes" goes by the last step before it. The amount itself counts. Such a reminder has to be answered here, too.
  The same if the clock of this device is behind: right answers from the others count only once it gets there.
- **Free window**: every gap of at least 15 minutes between busy events (sleep is one) in which nothing is
  running. While it lasts and there are open tasks, Kaboome alerts the same way, offering the tasks committed
  to today, until one is started. Whoever wants quiet enters a "free time" event ("Take a break"), or
  answers "Not now". Kept is only the time of that answer: a window that had begun by then stays quiet, for 24 hours at
  most; what begins after the next busy time is a new one. The person's devices exchange it as a `marks` record of its
  own (`FREE_WINDOW` in place of an item's UID; the latest counts, but none more than ten minutes ahead of now, as from
  a wrong clock). 0.2.0 leaves that record alone and goes on alerting.
- The app checks every 30 seconds, and every second while it rings, so that any answer ends it at once (the phone's alarm
  service looks at `alarm.json` every 2 seconds). On macOS, closing the window keeps the app running so alarms still
  come; ⌘Q quits. On other systems they come while the app runs.

## Milestones

1. **Core offline** ✅: model, reading and writing vdir, crypto, scheduler, review, CLI `kb`. Runs entirely without Google.
   Still open:
   - Crypto runs via `aws-lc-rs` without FIPS mode. The validated platform modules come in M4.
   - Settings are not editable yet.
2. **Google sync** ✅ (against a file-based mock): incremental sync, encrypted records,
   3-way merge with HLC, delete versus edit, blockers, plaintext copies, writing back native events.
   Still open:
   - real Google connection: built (`crates/kaboome-google`: OAuth with PKCE and loopback, strict TLS, PATCH instead of PUT),
     but **not yet tested against real accounts**. For setup see [docs/GOOGLE_SETUP.md](docs/GOOGLE_SETUP.md).
     To check on the first real run:
     - first complete fetch with `singleEvents=true` without a time limit (data volume, recurring events)
     - whether the three permissions suffice for everything
   - TLS pinning to the Google Trust Services roots
   - background sync while unreviewed changes are in the folder
     (until then, `kb sync` requires an empty review)
   - plaintext release for tasks (so far only for events)
   - sync of settings
3. **Desktop UI** ✅ (first version, `apps/desktop`): Tauri 2 and Svelte 5. Week and day views in the style of Google Calendar,
   task list and editor, review view, sync, local assistant.
   Still open:
   - moving blocks via drag & drop
   - editing settings (time zone, horizon, deadline pressure threshold)
   - encrypted APFS volume
4. **Devices**: recovery code, QR pairing, Android build with background sync.
5. **AI harness**: `AGENTS.md`, example skills.

## Prerequisites

- Rust toolchain (rustup), later Android SDK and NDK.
- A Google Cloud project with OAuth clients (desktop and Android) and the Calendar scope.
  The project must be set to **"In production"**, otherwise the refresh tokens expire after 7 days.
  For personal use this works without verification; Google then shows a warning.

## Open

- Total size of the description per event at Google: if a record exceeds the limit,
  it is split across `extendedProperties`.
- Volume handling (creating, mounting and unmounting the APFS volume) comes in milestone 3.

### Outbound mail

Only the visible composer's Send action invokes the submission command. It
validates a single recipient and rejects header control characters. Gmail and
SMTP use a MIME builder. Graph submits a plain-text message. SMTP credentials
are sealed with the IMAP mailbox and require TLS. No outbox, automatic send,
background retry or assistant tool can submit a draft.

### Mail actions

Mail actions target an ID in the selected folder cache. IMAP checks UIDVALIDITY
and uses UID MOVE or UID STORE. Gmail changes labels and Graph moves messages or
updates isRead. There is no permanent deletion. Local reminders are sealed per
mailbox with a new acknowledgement key each time and feed the existing alarm
loop. Their acknowledgement bypasses the calendar marks record.
