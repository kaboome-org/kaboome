# Meeting invitations

Sync calendars first. On desktop open **Review → Import invitations** and choose
an ICS or EML file (up to 2 MiB). For a mail containing just a supported join
link, supply the missing times. The email body stays out of the calendar.
Check the sender and details before approving. Mail is untrusted and organizer
addresses are not proof of identity. Approval creates or changes an encrypted
personal event. Kaboome sends no RSVP.

Calendar sync owns native events, including declines. The importer remembers
provider iCalendar UIDs locally and also checks time with title or join link.
A later native entry can still overlap an already approved import. Review and
remove the local copy in that case. Revisions use UID, SEQUENCE and DTSTAMP.
Rejected versions stay dismissed on this device. Review a pending proposal
before importing another revision. One VEVENT per calendar part is supported,
including simple recurrence rules. Use calendar sync for individual exceptions
and unsupported time zones.
