# Setting up Outlook / Microsoft 365

Every Kaboome calendar can live on Google or on Outlook (Microsoft Graph), including the private one
that holds the encrypted data calendar. For this, Kaboome needs an **app registration** at
Microsoft. It is a public client without a secret; the client ID is not secret.

## Before you start

As with Google: for work accounts, check whether IT allows third-party applications with calendar access.
Many tenants require admin consent (error message "Admin approval required").

## 1. Register the app

1. <https://entra.microsoft.com> → **Applications** → **App registrations** → **New registration**.
2. Name `Kaboome`. **Supported account types**: "Accounts in any organizational directory and personal
   Microsoft accounts" (tenant `common`). If you only connect a company account, you can restrict it to your own tenant
   and then enter it below as `tenant` (`organizations`, `consumers`, tenant ID or domain).
3. **Authentication** → **Add a platform** → **Mobile and desktop applications** →
   custom redirect URI `http://localhost` (without a port; Microsoft ignores the port for localhost).
4. **Authentication** → **Advanced settings** → **Allow public client flows** = **Yes**.
   No client secret, no certificate.
5. **API permissions** → **Microsoft Graph** → **Delegated**: `Calendars.ReadWrite`, `User.Read`,
   `offline_access`.

   These also cover writing an event into a guest's calendar that is connected here (their own login, or a calendar
   they share with you and let you edit) and sending invitations by e-mail. Neither needs `Calendars.ReadWrite.Shared`
   or a mail permission, because Kaboome opens shared calendars through your own calendar list. That is what
   Microsoft documents; it has not been tried with a real shared calendar. Kaboome learns whose shared calendar it is
   when you choose it: choose one connected with an older version again.

   **Optional**: `People.Read`, for "Suggest contacts" when inviting people (the people you work with, from
   Microsoft's people list). Kaboome asks for it only when you tick that option for an account; signing in
   never needs it. Kaboome uses a separate access token for it, so withdrawing it never breaks the calendar.
   Names and addresses stay on the device and never go into a calendar. Turning the option off in Kaboome
   forgets them; the consent itself is withdrawn at <https://myapps.microsoft.com> (or by an admin).

## 2. Client ID in Kaboome

Put a file `outlook_client.json` (the name must start with `outlook_client`) in the repository root; it is
in `.gitignore`:

```json
{ "client_id": "<Application (client) ID>", "tenant": "common" }
```

**Downloaded app:** click **Sign in** on an Outlook calendar; if the app has no registration yet, a
dialog asks for this file. Instead, you can put `outlook_client.json` into the Kaboome folder or next to
the program (on Windows the install folder, e.g. `%LOCALAPPDATA%\Kaboome`).

**Own build:** `apps/desktop/src-tauri/build.rs` builds it into the app, like the Google client.
Alternatively, set `KABOOME_OUTLOOK_CLIENT=<file or client ID>` when building. The CLI reads the same
variable at runtime.

## 3. Add a calendar and sign in

In the app: **+** beside "Calendars" → **Outlook** → name → **Sign in**.
For the private calendar, switch the selection field to "Outlook" before the first sign-in.

```
kb account add "ACME" --provider outlook     # prints the ID, e.g. acme
kb account login acme
kb account calendars acme                    # choose another calendar of the login:
kb account use acme <calendar-id>
kb sync
```

## Differences from Google

- **No hidden calendar.** Graph cannot hide calendars; the data calendar "Kaboome"
  is visible in Outlook. Its entries are all on 2000-01-01 and are encrypted.
- **IDs.** Graph assigns event IDs itself. Kaboome stores its own IDs in extended properties
  and keeps a mapping in `.kaboome/outlook-<account>.state` (rebuilt if lost).
- **Fetching** via `calendarView/delta` in a window from 30 days back to 400 days ahead.
- **Invitations.** Graph cannot suppress notifications: if you change an event in Kaboome
  that you organize in Outlook, the attendees get an update.
- **TLS.** Microsoft does not offer ML-KEM; the connection uses TLS 1.3, AES-256-GCM and P-384,
  so it is not post-quantum secure.

**Not yet tested against a real tenant** (current state of the implementation): If-Match/412 on
event PATCH, `calendarView/delta` on non-default calendars, large extended properties.

## Optional Outlook mail client

For invitation detection alone use delegated Microsoft Graph `Mail.Read`.
For a full mailbox add delegated `Mail.ReadWrite` and `Mail.Send`. The mail
sign-in requests these with `offline_access` only after you enable the full
client. Calendar scopes and login remain separate. An organization may require
administrator consent. Disconnect the mailbox locally and revoke the grant
in the Microsoft account to withdraw access.
