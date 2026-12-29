# Meeting invitations

Sync calendars first. On desktop open **Mail** (beside the calendar at the top) and choose
an ICS or EML file (up to 2 MiB). For a mail containing just a supported join
link, supply the missing times. The email body stays out of the calendar.
Check the sender and details before approving. Mail is untrusted and organizer
addresses are not proof of identity. Approval creates or changes an encrypted
personal event. Kaboome sends no RSVP.

Calendar sync owns native events, including declines. The importer remembers
provider iCalendar UIDs locally and also checks time with title or join link.
If a native entry arrives after approval with the same iCalendar UID, the
desktop proposes removing the imported copy once. Both remain until approval. Revisions use UID, SEQUENCE and DTSTAMP.
Rejected versions stay dismissed on this device. Review a pending proposal
before importing another revision. One VEVENT per calendar part is supported,
including simple recurrence rules. Use calendar sync for individual exceptions
and unsupported time zones.

## Optional inboxes

In **Mail**, connect an IMAP host, implicit TLS port
(normally 993), username and app password. No cleartext or STARTTLS fallback.
The server must support LOGIN over TLS. Use a dedicated account if possible.
Kaboome examines INBOX read-only after a successful calendar sync. The first
pass reads up to 25 recent messages, then up to 25 new messages per sync by
UID. Oversized messages are skipped. Return to this view to time or dismiss
link-only suggestions (up to 100), or disconnect. Disconnecting forgets the
local login and drafts. Revoke the app password separately at the provider.

The local state database stores credentials, cursors and drafts in an authenticated
encrypted envelope under the device's vault keys. They are never synced or put in
data/. The current development keystore stores the key on disk. Protect the vault
with OS permissions and disk encryption. Reconnect after master key rotation.

### Gmail

Enable the Gmail API for the existing Google desktop client and add
`https://www.googleapis.com/auth/gmail.readonly` to its consent screen.
Choose **Gmail** under "Mailboxes" in the Mail view. This separate consent
allows reading the entire mailbox. Check organization policies before granting
access. Calendar sign-in does not request mail permissions. Disconnecting
removes the local mail grant. Revoke provider access separately if needed.

Gmail and Outlook check only messages received since you connected the inbox.
For existing connections without a saved start time, the first check after the
update sets that boundary. Archiving mail cannot bring pre-connection messages
into review. Each successful desktop sync checks the newest 100 matching Inbox
IDs and reads up to 25 unseen messages. Bursts larger than the window may be
missed. Import older mail as EML.

### Outlook and Microsoft 365

Add delegated Microsoft Graph **Mail.Read** to the desktop app registration
described in [Outlook setup](OUTLOOK_SETUP.md). Select **Outlook**
under "Mailboxes" in the Mail view. Only this sign-in requests Mail.Read and offline_access.
The permission allows reading all messages. Tenant approval may be required.
The app reads Inbox MIME through Graph and stores rotated refresh tokens
locally. No local Outlook installation or Windows automation is needed.
Disconnecting the mailbox leaves the calendar connected.

## Android home screen

Add **Kaboome · Mail** from the widget picker. Tap its header, or open **Mail** in
Kaboome, to connect a mailbox on this phone. After calendar sync, invitations appear
first. Tap one for details. Join opens 15 minutes before the start and stays
available through the meeting. Add, update, remove and decline are on the
large size, beside the address of the sender. They are local review decisions that
take effect at once, and they send no reply. The medium size leads to the review.
For a link without a date, choose times in Kaboome.

Recent mail is off by default. Enable it in the Mail view, below the
mailboxes, to show the last ten senders, subjects, times and unread marks. Anyone who can see your home screen
can see these details. A tap opens Gmail or Outlook on the web or in its app.
For IMAP, Android tries the message ID and falls back to the email app if needed.
The email app or browser must be signed into the corresponding account.

## Optional full mailbox

Invitation-only access stays available. Enabling the full client asks for a
separate sign-in on Google and Microsoft. Check the account picker carefully.
A new login replaces the previous local mailbox for that provider, including
its cache and undated suggestions. For IMAP the explicit switch enables use of
the existing login beyond INBOX. See [Google setup](GOOGLE_SETUP.md) and
[Outlook setup](OUTLOOK_SETUP.md).

Folder listings are fetched separately from invitation detection. Opening
messages fetches MIME up to 2 MiB and caches the readable text locally.
No remote images are loaded. The latest 20 opened messages per folder are
cached with up to 65,536 characters each. Disconnecting removes that cache.

## Composing and replying

Only Send submits a message. The plain-text composer uses the chosen mailbox
and one visible recipient. Gmail uses its profile address. Outlook uses the
signed-in account. For IMAP enter the sender address and separate SMTP host,
port, username and app password. Choose implicit TLS (usually 465) or mandatory
STARTTLS (usually 587). Saving checks authentication without sending a message.
SMTP does not guarantee a copy in Sent. If submission times out, check your
mailbox before resending. Free-time suggestions disclose only the slots you
insert into the editable draft.

## Organizing messages

Read and unread, archive and move to trash change the original mailbox only
after a tap. IMAP moves require MOVE and the corresponding server folder.
Kaboome never expunges a folder. Later reminders are encrypted on this device,
ring until acknowledged and do not sync. Moving a message to the archive or trash keeps the reminder. IMAP and Outlook may change its ID, so the reminder then keeps only a snapshot without a link. Disconnecting clears reminders. Creating
a task opens a draft for review. Only the details you save with the task go
through regular calendar sync.
