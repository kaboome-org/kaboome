# Setting up Google

You need these steps once, before Kaboome talks to the real Google Calendar.
Until then everything runs against the mock (`kb init --mock-google <file>`).

Time: about 20 minutes. The Google Cloud Console renames menus from time to time.
If an item is named differently, search for the term in bold.

## Before you start: are you allowed to do this with your work account?

Kaboome reads your work calendar and creates "Busy" blocks there. Clarify two things first:

- **Workspace admin**: Many organizations block unverified third-party apps.
  Sign-in then fails with "Access blocked". IT can mark the client ID as trusted under
  *Security → API controls → App access control*.
- **Policies**: Work events end up in plaintext in your local Kaboome folder.
  The contents do not go to the private Google account; only "Busy" times appear there.
  Still, check whether this is compatible with your employer's policies.

## 1. Create a project

1. Open <https://console.cloud.google.com> and sign in with your **private** account.
2. Click the project picker at the top → **New Project** → name `Kaboome` → **Create**.
3. Make sure `Kaboome` is now selected at the top.

## 2. Enable the Calendar API

1. Menu → **APIs & Services** → **Library**.
2. Search for **Google Calendar API** → **Enable**.

## 3. Consent screen (Google Auth Platform)

1. Menu → **Google Auth Platform** (formerly "OAuth consent screen") → **Get started**.
2. **App Information**: name `Kaboome`, support email = your private address.
3. **Audience**: **External**. "Internal" does not work, because a private Gmail account is involved.
4. **Contact Information**: your address → accept the policy → **Create**.
5. **Data Access** → **Add or remove scopes**:
   - `https://www.googleapis.com/auth/calendar.events`: read and write events (both accounts)
   - `https://www.googleapis.com/auth/calendar.app.created`: create its own calendar "Kaboome" (private)
   - `https://www.googleapis.com/auth/calendar.calendarlist`: find the Kaboome calendar again on a second
     device and hide it in the Google UI

   They also cover inviting guests by e-mail: Google sends the invitation, Kaboome needs no access to Gmail for it.

   After sign-in, Kaboome checks whether all three were granted. Google lets you uncheck individual boxes.

   **Optional** (only for "Suggest contacts" when inviting people; add them if you want the feature):
   - `https://www.googleapis.com/auth/contacts.readonly`: your Google contacts
   - `https://www.googleapis.com/auth/contacts.other.readonly`: "other contacts" (addresses you wrote to)

   Both are **sensitive** scopes. Kaboome asks for them only when you tick "Suggest contacts" for an account
   (incremental consent: a second consent screen lists "See and download your contacts" and "See and
   download contact info automatically saved in your 'Other contacts'"). Signing in never needs them, and
   unticking them there only turns suggestions off. Kaboome keeps names and addresses on the device (in
   `.kaboome/state.db`) and never writes them into a calendar. Turning the option off in Kaboome forgets them;
   the permission itself is withdrawn at <https://myaccount.google.com/connections>. Also enable the
   **People API** for the project (**APIs & Services** → **Library**), else fetching answers 403.

   Kaboome does not aim for Google's verification of these scopes. With your own, unverified client Google
   shows an **"unverified app"** warning when you turn the option on; you confirm it (**Advanced** → **Go to
   Kaboome**). That works for the accounts listed as test users and, in production, for up to 100 users of
   the client. Leave the scopes out of the consent screen if you do not want the feature: sign-in never
   needs them.

   **Optional** (only for meetings that schedule themselves and avoid times when guests are busy, option
   "Look at when guests are free"):
   - `https://www.googleapis.com/auth/calendar.events.freebusy`: when people who share it with you are busy

   Kaboome reads times only and stores none of them. Asking tells Google whom you want to meet before an
   invitation is sent, so it is off until you turn it on for an account. If the scope is missing from your
   consent screen or you untick it, only this lookup is off: Kaboome says so once, and meetings are set up
   without it. To use it later, add the scope here and turn the option on again.
6. **Audience** → **Test users**: add all Google accounts you want to connect.

## 4. Switch to "In production" (important)

As long as the app is in **Testing** status, the refresh tokens expire after **7 days**.
After that you would have to sign in again every week.

1. **Branding**: Google only lets you publish an external app once it has a home page and a
   privacy policy. Enter Kaboome's project page (or the German one, if you prefer):
   - **Application home page**: `https://kaboome-org.github.io/kaboome/`
     (German: `https://kaboome-org.github.io/kaboome/de/`)
   - **Application privacy policy link**: `https://kaboome-org.github.io/kaboome/#privacy`
     (German: `https://kaboome-org.github.io/kaboome/de/#privacy`)

   → **Save**. Without these two links, publishing fails and sign-in keeps the 7-day limit.
2. **Audience** → Publishing status → **Publish app** → confirm.
3. Verification by Google is not needed for personal use. During sign-in you will then see
   "Google hasn't verified this app" → **Advanced** → **Go to Kaboome (unsafe)**.
   This is normal for self-registered apps. A limit of 100 users applies.

## 5. OAuth client for the desktop

1. **Google Auth Platform** → **Clients** → **Create client**.
2. Application type **Desktop app**, name `Kaboome Desktop` → **Create**.
3. **Download JSON**. The file is named something like `client_secret_….json`.
4. Do **not** put the file in the repository. Keep it e.g. in `~/.config/kaboome/` with permissions `600`.
   For desktop apps the "secret" is technically not secret. It still does not belong in public.

## 6. The phone

The phone uses the same client; it needs neither a file nor a client of its own. On the desktop open
**Settings → Add a device** and scan the QR code with Kaboome on the phone: it carries the recovery code and
this client (client ID and secret). Then sign in on the phone.

- Both devices need a version that knows this. An older version on the phone says that the recovery code is invalid;
  update it, or enter the code as text.
- The **code to copy** does not contain the client. If you type it instead of scanning, the phone asks for the
  `client_secret_….json`, unless its build has a client.
- **Do not photograph or share the QR code.** It contains the keys to your data, which are of use to someone who also
  gets into your Google account. With the client, someone could ask others to sign in under the name of your project or
  use up its quota; it opens neither your account nor your calendar.
- **If somebody has seen it:** rotate the personal key in Kaboome, and in the Cloud Console under
  **Clients** → `Kaboome Desktop` add a new secret and delete the old one. Then give the new file to the desktop and
  add the phone again.

## 7. Connect Kaboome

**In the app** (e.g. a downloaded release): click **Sign in**. If the app has no Google client yet,
a dialog asks for the `client_secret_….json`; choose it and Kaboome keeps a checked copy in
`.kaboome/`. Instead, you can also put the file into the Kaboome folder or next to the
program (on Windows the install folder, e.g. `%LOCALAPPDATA%\Kaboome`); Kaboome finds every
`client_secret*.json` / `google_client*.json` there.

**With the CLI:**

```
kb --dir <folder> google setup <path/to/client_secret.json>
kb --dir <folder> account login private     # browser: sign in with the private account
kb --dir <folder> account add "Work"        # further calendars, ID e.g. work
kb --dir <folder> account login work        # browser: sign in with the work account
kb --dir <folder> account list
kb --dir <folder> sync
```

- `kb google setup` stores only the **path** to the client file, not its contents.
- Signing in creates the hidden calendar "Kaboome" in the private account.
  On further devices it is found again.
- Each device signs in by itself. Logins are not copied between devices.
- ⚠ In the current development state, the refresh tokens are stored in `.kaboome/dev-token-*` (permissions 600),
  not yet in the keychain.

If something goes wrong, the error message from the terminal is what's needed to help.
Please check beforehand that it contains no tokens. Kaboome does not print any, but better safe than sorry.

## Optional Gmail client

Calendar sign-in does not ask for mail. For invitation detection alone enable the
Gmail API and add `https://www.googleapis.com/auth/gmail.readonly` to the consent
screen. For the full client add `https://www.googleapis.com/auth/gmail.modify`
which [also permits sending](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/send). Kaboome asks for it only
when you explicitly enable the full mailbox. It allows reading, changing,
trashing and sending mail. Existing invitation-only connections keep their
permissions. Select the intended mailbox when prompted. Disconnect locally and
revoke access in the Google account to withdraw the grant.
