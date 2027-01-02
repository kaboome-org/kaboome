# Changelog

What changed for people who use Kaboome. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
the versions follow [SemVer](https://semver.org). What the next release changes is in [changelog.d](changelog.d).

## [Unreleased]

## [0.5.0] - 2027-01-02

This version is about keeping your devices in step: edits, deletions and invitations now survive more of what can go wrong
between them, and details you have hidden stay hidden. On the phone, scrolling through the day no longer changes the day.
**Please update all your devices.**

**Before you update:**
- Keep a backup of your Kaboome folder, and update **all** your devices. The errors under "Fixed (also in 0.4.0)" can
  still happen as long as one of them stays on 0.4.0, and what is lost or shown there concerns all of them.
- Decide on what waits in the review first. When it starts for the first time, this version finishes what 0.4.0 may have
  left half saved. In rare cases it could mistake an edit waiting there for such a leftover.
- The first sync reads your calendars once from the start. It can take longer than usual.
- **On Android, Kaboome offers you this version by itself**, or look under Settings → General → Updates. If Play Protect
  or Samsung's Auto Blocker stops it, 0.3.0 and 0.4.0 say so and show the way; 0.2.0 does not. You can also install the APK by
  hand over the existing app. From 0.1.0 you do that in any case. Desktop apps are always updated by hand.
- On Android there is no way back to an earlier version except uninstalling, and that deletes the app's data on the phone.
  So sync first, and have your recovery code at hand: with it, Kaboome gets everything that was synced from your calendar
  again.
- **Android says "App not installed"?** Then you probably have a test build from before 27 December 2026, signed with
  another key. Sync, uninstall the app once, install 0.5.0 and add the phone again with "Add device" on another device, or
  with your recovery code.

### Fixed (also in 0.4.0)

These errors are in 0.4.0 as well. Where something helps until all your devices have the new version, it says so.
The two marked "Security" and the one about the app ending while it saves (#313) are in all earlier versions, too. For
the others this was not checked for each version, so assume that older ones have them as well.

- **Security: on a computer, an iPhone or an iPad, details you had hidden stayed readable while another change waited in
  the review.** Now they leave the calendars all the same, also if you delete the event, encrypt it again in a group or change its
  text. If you deleted it while another device was editing it, moved it to another calendar or only deleted or moved
  one of its occurrences, or if it is an invitation you have sent, this still waits until you have decided. (#283)
- **Security: details you had hidden showed up again if another of your devices had just edited the event and a
  change to it waited in the review.** The two devices took turns removing and showing them until you had decided.
  Now they stay hidden. If the other device has rewritten the same text, its newer version counts, as always. (#273)
  - *With 0.4.0, for both:* decide on what waits in the review first, then hide the details and sync. If you have hidden
    them already, decide now and sync.
- With Google, an event or task you deleted on one device no longer stays on another one that had to read its calendar
  anew, for example after a change of the key or a long time offline. (#280)
- An event from Google or Outlook that you changed in Kaboome after it had been deleted in its calendar stayed on that
  device, with an error at every sync. Now it goes, and the sync says once that your change is gone too. Events an
  older version has already left behind like this stay until you delete them in Kaboome. (#266)
- With several devices, guests no longer get the same change of an invitation twice, nor an outdated version after a
  newer one, and a guest's answer no longer brings back an event you deleted on another device. (#279)
- Guests no longer get an old version of an invitation, such as a note you had removed, after its encrypted record was
  damaged at Google or Outlook. (#260)
- Edits now survive when the encrypted record of the same item is damaged at Google or Outlook more than once before
  all devices have heard of it. All devices need this version for that. (#226)
- An edit no longer gets lost when the encrypted record of an event with very long notes is damaged at Google or
  Outlook. Only if the event almost fills a whole record can that still happen. (#305)
- "Undo" is no longer offered after you sign out, choose another calendar or remove an account. It could bring an
  event back into Kaboome whose calendar was gone. (#228)
  - *With 0.4.0:* delete such an event by hand in Kaboome.
- Scrolling up or down through the day on the phone no longer lands on the previous or next day. Only a clear swipe
  sideways changes the day. The same goes for the 3-day and week view on touch screens. (#315)
- "Today" on a touch screen stays on today, even if you tap it right after a swipe and then touch the calendar. (#317)
- `kb` no longer repeats a recovery or invitation code in an error message, wherever it was typed by mistake. Such
  messages end up in issues and chats. (#292)
- `kb` no longer runs a command with a word too many. So far it ignored the word: `kb key rotate <code>`, typed instead
  of `kb key rekey`, made a new key that all other devices then needed. (#295)
- If the app ended while it was taking over changes of another device, a change nobody had made could wait in the
  review. It held up the sync on a computer, an iPhone or an iPad, and approving it undid the other device's change
  everywhere. Now Kaboome finishes at the next start what it was saving, also in a folder 0.4.0 left like that. (#313)
  - *With 0.4.0:* after a crash, look at what waits in the review. Reject what you did not change yourself, and approve your
    own edit.

### Known limitations

- **Hardly tried on real devices or accounts yet.** What is new was tested automatically, with simulated calendars and in a
  browser. The updates from 0.3.0 and 0.4.0 and the widgets were tried in an Android emulator only, without a connected
  calendar, and the alarm after a restart and for a missed reminder (#248, #254) on one Android phone. Not tried for real:
  updating from within the app, inviting a guest whose calendar is connected, the assistant on a phone, a complete sign-in
  to Claude, scrolling and swiping through the days (#315, only with simulated touch), and real Gmail, Outlook, IMAP and
  SMTP accounts. Your reports help.
- **Let all your devices sync before you move an event to another calendar or group,** and again before you edit it on
  another device. If another device has changed the event and cannot reach the new calendar at that moment, its change can
  be lost without a message, or the move is undone. In both cases an old copy can stay behind, in the calendar you moved the
  event from or in the one you moved it to. If that is the calendar of a group, its members may still be able to see it,
  even after you delete the event; and a device you add later can show the event again. 0.4.0 has this, too. (#242, #274)
- If you hide details, or take a note out, on one device while another change to the event waits there, and then show them
  again on another device before you have decided, the first device takes them out again, without a message. Decide on
  what waits first. (#294)
- On a computer, an iPhone or an iPad, most changes waiting in the review still hold up the whole sync. What you hide leaves
  the calendars all the same; everything else waits until you have decided. (#283)
- If an event from Google or Outlook was left behind on a device by an older version, with an error at every sync, delete it
  in Kaboome by hand. (#266)
- **With the private calendar at Outlook,** an event or task you delete on one device can stay on another one that has to
  read that calendar from the start, for example after a change of the key. Delete it there as well. (#288)
- If the encrypted entry of an event whose notes almost fill a whole entry (about 30,000 characters) is damaged, a change
  made on another device can still get lost. (#305)
- If Kaboome 0.4.0 or older ended while you undid something, removed an account or it planned focus time, a change you did
  not make can still wait in the review after the update. Reject it. (#313)
- **Outside Central European Time:** working hours, focus time and what repeats are planned by the time in Berlin, not that
  of your device. The calendar and the widgets show the right times. (#235)
- **Desktop builds are not signed.** macOS: right-click the app and choose Open on the first start. Windows: SmartScreen
  shows a warning.
- **iOS:** the file is unsigned and has to be signed again with your own Apple ID. It has no mail client and no assistant,
  and it may be added to a release later than the others.
- **Sign-in:** if a build comes without its own Google and Outlook clients, the app asks for your client file on the first
  sign-in (see the README).
- Keys are kept in a file on the device, not yet in the keychain of the operating system, and the folder has no encrypted
  volume of its own. Protect your device with disk encryption.
- Recurring events cannot be sent as Google or Outlook invitations yet.
- Kaboome is an experimental project and is not certified.

## [0.4.0] - 2026-12-31

You can set goals per week for repeating tasks, choose how focus time is planned, and have working hours that go past
midnight. On the phone, the alarm stops within seconds of your answer and is right again after a restart. This version also
fixes errors that could show details you had hidden, or lose a move into a group: **please update all your devices.**

**Before you update:**
- Keep a backup of your Kaboome folder, and update **all** your devices. The errors under "Fixed (also in 0.3.0)" can
  still happen on a device that stays on 0.3.0, and what is lost or shown there concerns all of them. One example: if you
  hide details on a device that still runs 0.3.0 while a change waits there, they stay readable in the calendars until you
  have decided. (#269)
- **Use these only once every device has the version named:**
  - Goals per week: 0.3.0 or newer, in a group on the devices of all members. An older one removes the goal when it changes
    the task.
  - Changed settings for focus time: 0.2.0 or newer. With an older one, focus time moves back and forth.
  - Working hours past midnight: 0.2.0 or newer. An older one stops syncing until it is updated.
- **Did you save a break from "Free time until 22:00" (or 23:00)?** It may run until the year 9999, and Kaboome reports no
  free time until it is ended. A bar in the app points it out and ends it with one tap. (#263)
- **On Android, Kaboome offers you this version by itself**, or look under Settings → General → Updates. If Play Protect or
  Samsung's Auto Blocker stops it, 0.3.0 says so and shows the way; 0.2.0 does not. You can also install the APK by hand
  over the existing app. From 0.1.0 you do that in any case. Desktop apps are always updated by hand.
- On Android there is no way back to an earlier version except uninstalling, and that deletes the app's data on the phone.
  So sync first, and have your recovery code at hand: with it, Kaboome gets everything that was synced from your calendar
  again.
- **Android says "App not installed"?** Then you probably have a test build from before 27 December 2026, signed with
  another key. Sync, uninstall the app once, install 0.4.0 and add the phone again with "Add device" on another device, or
  with your recovery code.

### Added

- **Goals per week** for repeating tasks, for example sport on 3 days a week, whichever they are: choose it under "Goal"
  in the task. Kaboome reserves time on each day until the goal is reached and shows "2 of 3 this week"; then you have
  the rest of the week off. The assistant can suggest one, too, and the review shows it. **Update all your devices to
  0.3.0 or newer first,** in a group those of all members: an older one removes the goal when it changes the task, even
  by checking off a day. (#164)
- **You can change how focus time is planned,** in the settings: the break between two blocks, the shortest and the
  longest block, and from which length on free time is announced. It applies to all your devices. **Every one of them
  needs 0.2.0 or newer:** an older one keeps planning in its own way, and focus time then moves back and forth. (#137)
- **Working hours can end on the next morning,** for example 22:00 to 06:00. The time after midnight counts to the day the
  hours began on. The assistant and files in the folder can set them, too. **Update all your devices to 0.2.0 or newer
  first:** an older one stops syncing until it is updated; it loses nothing. (#131)
- If a change waits for your approval and the event was deleted on another device meanwhile, Kaboome says before you
  approve that this brings the event back. On a computer that mostly works for changes from mails only: while a change
  from the folder or the assistant waits there, it does not sync. (#240)
- The assistant and MCP clients can suggest checking off one day of a repeating task ("I did my sport today"), or
  opening it again, also together with the time worked. The review names the day. It now also shows it when a file in
  the folder checks off a day of a task. (#250)
- If you saved a break that runs until the year 9999 (see "Free time until 22:00" below), Kaboome points it out and ends it
  with one tap. Until then it sees no free time. It changes nothing by itself. (#263)

### Fixed (also in 0.3.0)

These errors are in 0.3.0 as well. Where something helps until all your devices have the new version, it says so.

- **Security: an event you had deleted could come back with its details readable.** Affected are 0.1.0, 0.2.0 and 0.3.0;
  for 0.1.0 we only read the code. It takes an event that others could read, shown with details in a calendar or not encrypted
  in a group. If you deleted it on one device while another one had a change to it, the event came back, and
  title, time, place and notes were readable there again, for the calendar's provider and for everyone who can read event
  details there. An event still comes back, as no change of yours is thrown away, but now without its details: your other
  calendars show "Blocked" until you confirm them again, and in a group it is encrypted. (#240)
  - **Install 0.4.0 on all your devices.** One that stays on 0.3.0 still brings such an event back with its details.
  - The same could happen for a short time, until the next sync, if you deleted an event or hid its details while another
    device had a change to it that was not sent yet and a further one waiting in the review. (#265)
  - *With 0.3.0:* before you delete such an event, decide on your other devices what waits for it, sync them, and then sync
    this one. If you have deleted it already, reject what waits for it on the other devices; approving brings it back
    readable.
  - **If an event has already come back, hide its details again, also after the update:** 0.4.0 does not do that by itself.
- **Security: details you had hidden stayed readable while another change to the event waited in the review.** If that change
  came in before the next sync, the calendars showed the details until you had decided; with 0.2.0, your other devices put
  them back at each sync. Now an Android phone hides them at its next sync, unless another device has edited the event in
  the meantime: then this lasts until you have decided, as before (#273). On a computer, an iPhone or an iPad, most changes
  waiting in the review hold up the whole sync, so there the details still stay readable until you have decided. (#269)
  - *With 0.3.0, and on a computer, an iPhone or an iPad with 0.4.0 as well:* sync right after you hide the details. If a
    change to the event comes into the review before that, decide on it soon.
- **Security: details you had taken back could show up again if an entry in your Kaboome calendar was damaged,** for
  example cut off or changed by hand. With 0.3.0 that lasted until the device on which you had taken them back synced, with
  0.1.0 and 0.2.0 possibly for good. Now Kaboome hides the details of such an event and asks you again. (#224)
- An event you move into a group no longer returns to its old calendar when another of your devices edits it before it
  hears of the move. Both changes stay, if that device reaches the group's calendar at its next sync; if not, see the known
  limitations. (#239)
  - *With 0.3.0:* after such a move, sync your other devices before you change the event there.
- `kb task done` and `kb task log … --done` on a repeating task ended the whole task instead of checking off one day:
  it was no longer planned or listed. The same if you checked off work that `kb task start` had started, or approved
  "done" for it when the assistant or an MCP client suggested that. Now the commands mean today, or the day you log, and
  say which day, and no suggestion ends a repeating task any more. The app's own buttons were not affected. Has it
  happened to you? Nothing is lost: in `data/tasks/<uid>.ics`, change `STATUS:COMPLETED` to `STATUS:NEEDS-ACTION` and
  approve the change, or run `kb task start <uid>` and `kb task stop`. (#246)
  - *With 0.3.0:* check off repeating tasks in the app, and reject a suggestion that sets one to done.
- **Android: after an update or restart of the app, the phone rang with the alarm from before.** It could be answered
  already on another device, and "Done" could acknowledge a reminder that it did not show. Now what still waits for an
  answer rings anew, and nothing else. (#248)
  - *With 0.3.0:* after a restart, look in the app at what is due before you tap "Done" on the alarm.
- **A reminder of an event from Google or Outlook that came due while Kaboome was not running,** for example during an
  update, never rang. Now it rings when Kaboome starts again, up to 15 minutes later. What you answered stays answered
  after a restart. (#254)
  - *With 0.3.0:* after an update or restart, look at the calendar for what has just begun.
- The ringing ends right away when you start a task, enter a break, or answer on another device and it syncs. Before,
  it could go on for up to half a minute. (#233)
- If you answered a reminder, or counted a step, on a device whose clock was ahead, your other devices stayed silent
  until that time, for other reminders as well. Now only an answer from a clock that is about right counts for them. You
  may have to answer such a reminder on a second device. (#223)
  - *With 0.3.0:* set the clock of that device right.
- With nothing planned ahead, Kaboome said "Free time until 22:00" (or 23:00). Now it says "Free time" without an end, or
  "for the rest of the day" if the next appointment is on another day. "Take a break" then suggests an hour; it used to
  suggest a break until the year 9999. (#263)
  - *With 0.3.0:* check the end before you save a break.
- The Android widgets show days and times in the time zone of the phone, like the app. Before, it was always that of
  Berlin. Working hours and what repeats are still planned in that zone. (#230)
- The Android widget "Today" also lists the task you are working on if it is not planned for today, as the app does. It
  comes first. Before, the widget could say "Nothing left for today" while a task was running. (#232)

### Known limitations

- **Hardly tried on real devices or accounts yet.** What is new was tested automatically, with simulated calendars and in a
  browser. The updates from 0.2.0 and 0.3.0 and the widgets were tried in an Android emulator only, without a connected
  calendar, and the alarm after a restart and for a missed reminder (#248, #254) on one Android phone. Not tried for real:
  updating from within the app, inviting a guest whose calendar is connected, the assistant on a phone, a complete sign-in
  to Claude, and real Gmail, Outlook, IMAP and SMTP accounts. Your reports help.
- **Let all your devices sync before you move an event to another calendar or group,** and again before you edit it on
  another device. If another device has changed the event and cannot reach the new calendar at that moment, its change can
  be lost without a message, or the move is undone. In both cases an old copy can stay behind, in the calendar you moved the
  event from or in the one you moved it to. If that is the calendar of a group, its members may still be able to see it,
  even after you delete the event; and a device you add later can show the event again. (#242, #274)
  - If you think this happened: before you delete the event, move it back, let all devices sync, move it to the right
    calendar again and sync once more. Enter the lost change again.
- **Sync right after you hide the details of an event.** If another change comes into the review before that, the details can
  stay readable in the calendars, or show up there again, until you have decided; so decide on it soon. That is so on a
  computer, an iPhone or an iPad, where most waiting changes hold up the whole sync, also those to other events; and on an
  Android phone if another of your devices has just edited the same event. (#269, #273)
- If you change a Google or Outlook event that was deleted there meanwhile, or approve a change to it, it stays on this
  device, and every sync says "Google events can only be created in Google" (also for Outlook). Delete the event in Kaboome
  as well, then the message is gone. (#266)
- If you remove a note from an open invitation and its entry in the Kaboome calendar is then damaged, the note can come
  back until the device that removed it syncs; the guests get two more mails, the first with the note. (#260)
- If the same entry is damaged twice, a change made on another device can get lost. (#226)
- "Undo" right after you removed an account can bring one of its events back in Kaboome. Delete it by hand. (#228)
- **Outside Central European Time:** working hours, focus time and what repeats are planned by the time in Berlin, not that
  of your device. The calendar and the widgets show the right times. (#235)
- **Desktop builds are not signed.** macOS: right-click the app and choose Open on the first start. Windows: SmartScreen
  shows a warning.
- **iOS:** the file is unsigned and has to be signed again with your own Apple ID. It has no mail client and no assistant,
  and it may be added to a release later than the others.
- **Sign-in:** if a build comes without its own Google and Outlook clients, the app asks for your client file on the first
  sign-in (see the README).
- Keys are kept in a file on the device, not yet in the keychain of the operating system, and the folder has no encrypted
  volume of its own. Protect your device with disk encryption.
- Recurring events cannot be sent as Google or Outlook invitations yet.
- Kaboome is an experimental project and is not certified.

## [0.3.0] - 2026-12-30

Kaboome counts what you do in a repeating task, gets a "Today" widget and more room for the calendar on the phone, and lets
you approve the assistant's suggestions right in the chat. It also fixes errors that lost finished days, amounts or edits
in some rare cases, and one that could make withdrawn event details readable again: **please update all your devices.**

**Before you update:**
- Keep a backup of your Kaboome folder, and update **all** your devices. The errors under "Fixed (also in 0.2.0)" can
  still happen on a device that stays on 0.2.0, and what is lost there is lost on all.
- **On Android, 0.2.0 offers you this version by itself**, or look under Settings → General → Updates. If nothing happens
  after "Download and install", Play Protect or Samsung's Auto Blocker may be stopping it; 0.2.0 does not say so yet. You can
  also install the APK by hand over the existing app. From 0.1.0 you do that in any case. Desktop apps are always updated
  by hand.
- On Android there is no way back to an earlier version except uninstalling, and that deletes the app's data on the phone.
  So sync first, and have your recovery code at hand: with it, Kaboome gets everything that was synced from your calendar
  again.
- **Android says "App not installed"?** Then you probably have a test build from before 27 December 2026, signed with
  another key. Sync, uninstall the app once, install 0.3.0 and add the phone again with "Add device" on another device, or
  with your recovery code.

### Added

- Count what you do in a repeating task, for example 60 push-ups or 5 km each time: set it up under "Count" in the task.
  Click the number of a counter to add any amount at once, or a negative one to take some back. Whole numbers only. (#144)
- What the assistant proposes can be approved or discarded right under its answer, one by one or all at once, on the
  phone too. It asks and warns like the review, and other changes waiting there are not touched. (#169)
- **New Android widget "Today"**: the tasks you committed to today and today's repeating tasks, to be checked off there.
  What has a time is listed at that time, the rest on top. Add "Kaboome · Today" from the widget list of your phone.
  (#144, #192)
- **"Not now" for free time:** the reminder "Free time until …" can be dismissed, in the app and on the phone's alarm
  screen. It then stays quiet until after your next appointment, for 24 hours at most, on all your devices that have this
  version; one with 0.2.0 goes on reminding you. Until now only starting a task or entering a break ended it. (#211)
- The installed version and a link to Kaboome on GitHub are at the bottom of the sidebar, on the phone at the bottom of
  the side menu. Click the version for its release notes; they open in your browser. (#208)
- Kaboome tells you about a new version on the desktop and on iOS too: once a day it asks GitHub, as the Android app does,
  and shows "Update to …" beside the version at the bottom of the sidebar. A click shows what is new and leads to the
  release page; on Android it brings the update banner back after "Later". GitHub sees your IP address and the version of
  the app. You can turn the check off in the settings under "General". (#214)
- Android: if Play Protect, Samsung's Auto Blocker or another protection stops an update, Kaboome says so, explains where
  the setting is and offers to try again. Before, nothing happened after tapping "Update". (#210)
- "Undo" for deleting, declining, finishing, checking off, splitting and saving changes, and now for every move and every
  day you choose, routines and focus time included. It is offered for a few seconds. Until then nothing is sent: no
  invitation is declined, no guest gets a mail. "Sync" sends at once and ends the offer. (#101)

### Changed

- An event that someone else's Kaboome wrote into your calendar with details now shows up in yours, and focus time is
  planned around it. Before, it was only visible in Google or Outlook. Your other calendars do not show "Blocked" for it
  yet, and a device that is not signed in to that calendar does not show it: that comes with a later version, once all
  your devices know these events (#198). (#155)
- You can invite someone whose calendar is connected in your Kaboome, for example your partner. Before, the address of
  every connected login was taken for your own and never offered. (#69)
- **The large Android calendar widget is now simply a list of your events** over its full width, with today's date at the
  top. The row of days and the task list beside the agenda are gone; for tasks there is the new "Today" widget. Widgets
  already on the home screen change by themselves.
- **More room for the calendar on the phone:** the row of days above it is gone. Swipe the day columns to get to other
  days, or tap the month at the top. There, in the side menu, you now also choose Day, 3 days, Week or Agenda. "Today" is
  a button in the header, with today's date on it. (#212, #213)
- Before an event is shown with details, Kaboome names exactly which calendar gets them: the calendar at Google or Outlook
  and the login, for example "Work: Projects (Google, kim@example.org)". (#180)
- Kaboome understands goals per week for repeating tasks, for example sport on 3 days a week: it reserves time until the
  goal is reached and shows "2 of 3 this week". They cannot be set yet: a later version will offer them, once all your
  devices can read them. (#144)
- If a change is edited while you look at it in the review, approving or discarding it does nothing, and the review shows
  the new state. (#169)
- Links in the assistant's answers no longer lead to addresses on your computer or in your local network. The questions
  before a link opens and before a change goes out in plain text start on "Cancel". (#170)

### Fixed (also in 0.2.0)

These errors are in 0.2.0 as well. Where something helps until all your devices have the new version, it says so.

- **Security: event details you had withdrawn could become readable again.** Affected are 0.1.0 and 0.2.0; the release
  candidates in between were not checked. It takes three things: you showed one of your events "with details" in another
  calendar and later set it back to "Blocked"; its entry in Kaboome's own calendar was then damaged; and a device that did
  not know of the withdrawal yet was the first to sync. Two devices are enough. Title, time, place and notes were then
  readable in that other calendar again, for its provider and for everyone who can read event details there, until the
  event was over or you withdrew them once more. We know of no real case, and of nothing in Kaboome that damages entries.
  Now the details are withdrawn again as soon as the device that withdrew them syncs; until then they can be readable
  (#224). (#60)
  - **Install 0.3.0 on all your devices.** With one of them on 0.2.0, everything is as before.
  - **Check your events:** the update does not repair what has already happened. If an event says "with details" again
    although you took that back, set it to "Blocked" once more. That removes the copy. What others have already read cannot
    be taken back.
  - *With 0.2.0:* after setting an event back to "Blocked", sync all your devices soon.
- **Security: an Android phone with a waiting change could bring back what you had changed elsewhere, also details you had
  withdrawn.** Affected is 0.2.0 on Android; 0.1.0, computers and iOS are not. It happened if a change to an event waited
  for your decision on the phone, for example a suggestion of the assistant or a new version of an invitation from a mail,
  and you changed or deleted the same event on another device. Each sync of the phone then put its older version back into
  your other calendars, until the other device synced again, over and over until you decided the change (#237):
  - Title, time, place and notes that you had taken back were readable there again, for that calendar's provider and for
    everyone who can read event details there. The same with an event you had deleted, and with a group's event that you had
    encrypted again.
  - In an event that you still show with details, a text you had removed came back, for example a note.
  - Guests of an open invitation got a mail with the old text at each round, and one with the new text after it.
  - An unencrypted event that you had moved to another group was readable in the old group's calendar again.
  - **Install 0.3.0 on your phone and sync it once.** That removes a copy it has written, even while the change still
    waits. With 0.3.0 on the phone, guests get no mails for the event while the change waits. What others have already
    read cannot be taken back.
  - **If you deleted the event or moved it to another group, reject what waits on the phone.** Approving it brings the
    event back into the old calendar, readable, and it stays there. That is so with 0.3.0, too; a later version will say it
    before you approve. (#240)
  - *With 0.2.0:* approve or reject on the phone what waits, sync it, and only then change the event on another device.
    If it has happened already, do the same; for a deleted or moved event, reject.
- **A finished day of a repeating task could disappear from the calendar**, with its amounts, if you made the task's time
  longer that evening and then checked off another line. (#179)
  - *With 0.2.0:* change the time of a task before you check off the day, or the next day.
- **A check mark on a finished day could be lost** if a change from the folder to that day's calendar entry waited in the
  review until the day was over. (#187)
  - *With 0.2.0:* approve or reject such changes on the same day.
- **A file in the folder that had a mistake in it was overwritten** when you changed or checked off the same item in the
  app, when the assistant or an MCP client suggested a change to it, when Kaboome planned again, or when a day ended. Now
  it stays until you correct it or reject it in the review. (#189)
  - *With 0.2.0:* run `kb check` right after editing files, and correct what it reports before you go on in the app.
- **A conversation with the assistant could go to an Ollama that had not been checked**, if you run two of them on this
  computer and the first one stopped at that very moment. With a cloud model there, it would have left your computer. Now
  it goes only to the one that has just said that the model runs here. (#196)
  - *With 0.2.0:* run only one Ollama.
- **The app closed by itself** when an IMAP server sent a warning ("disk almost full"), a message without a date or some
  other unusual answers. All earlier versions are affected. (#195)
  - *With 0.2.0:* if this happens to you, disconnect the IMAP mailbox.
- **A slow or broken mail server held up the sync of the calendars**, the Sync button and signing in, with an IMAP mailbox
  possibly for hours. Now mailboxes are checked on their own after each sync, with a time limit, and warnings about mail
  appear a moment later. You can disconnect a mailbox at any time, and a check that is still running then leaves nothing
  behind. (#200, #201)
  - *With 0.2.0:* quit Kaboome and start it again. If it happens again, disconnect the mailbox right after the start; your
    calendars stay connected.
- After two devices took back the same amount while offline, the next steps on that counter did not show. The same with a
  box that both checked or unchecked. (#173)
  - *With 0.2.0:* repeat the step until it shows.
- "Busy for a moment, please try again" appeared by itself, for example right after the start on a slow phone, and in rare
  cases a chat with the assistant was not saved because of it. (#225)
- Two clicks on a counter within one second counted only once. (#144)
  - *With 0.2.0:* click more slowly.
- A day of a repeating task that you checked off and then took back could stay in the calendar as done. (#144)
  - *With 0.2.0:* delete the entry in the calendar.
- **Changes from another device could be lost over a damaged entry** in the calendar: a device with an older version wrote
  that over it. One that was sealed with a key the device did not have yet was written over as well. Now such an entry is
  left alone, and a single damaged entry no longer costs a change; rare cases remain if the same entry is damaged
  repeatedly (#226). An item you deleted while its entry was damaged can come back once, with a message; delete it again.
  (#60)
  - *With 0.2.0:* if Kaboome says that an entry cannot be read, first sync the device on which you changed that item last,
    then the others. That is no guarantee, because devices also sync by themselves.
- **If Google or Outlook refused changes to a calendar**, for example because its owner no longer shares it, you could not
  choose another one for it. Now you can, and Kaboome says that its entries are left in the old one. If you get access
  back, choose the old one again, and Kaboome tidies them up. (#162)
  - *With 0.2.0:* sign that calendar out, sign in again, and choose the other one straight away. If that fails, remove the
    calendar in Kaboome and add it again; your own events and tasks in it move to your personal calendar. Either way,
    entries can stay in the old calendar, also those with details. Whoever has access to it can delete them there.
- If you invited someone whose calendar is connected in your Kaboome, both calendars got a "Blocked" on top of the event.
  Now neither does. Update all your devices: one with 0.2.0 keeps adding it again. (#161)
  - *With 0.2.0:* nothing to do, it shows nobody anything new.

### Known limitations

- **Hardly tried on real devices or accounts yet.** What is new was tested automatically, with simulated calendars and in a
  browser. The updates from 0.1.0 and 0.2.0 and the widgets were tried in an Android emulator only, without a connected
  calendar. Not tried for real: updating from
  within the app, inviting a guest whose calendar is connected, the assistant on a phone, a complete sign-in to Claude, and
  real Gmail, Outlook, IMAP and SMTP accounts. Your reports help.
- After an entry in Kaboome's own calendar was damaged, withdrawn details can be readable until the device that withdrew
  them syncs. (#224) If the same entry is damaged twice, a change made on another device can get lost. (#226)
- If you move an event into a group while another of your devices changes the same event before it has synced, the move
  can be lost: the event is back in its old calendar, with the settings it had there. If you encrypted it along with the
  move, it is then readable there again. Sync your other devices after such a move, before you change the event on them.
  If it has happened, move or encrypt the event again. (#239)
- If the clock of a device is ahead and you answer a reminder there, your other devices hold back their reminders until
  that time. (#223)
- "Undo" right after you removed an account can bring one of its events back in Kaboome. Delete it by hand. (#228)
- **Outside Central European Time:** the times in the Android widgets, working hours and planned focus time follow Berlin,
  not your device. The calendar in the app shows the right times. (#230)
- A task you started without choosing a day for it is missing in the Android widget "Today" while it runs. (#232)
- Goals per week for repeating tasks are understood but cannot be set yet. (#164)
- **Desktop builds are not signed.** macOS: right-click the app and choose Open on the first start. Windows: SmartScreen
  shows a warning.
- **iOS:** the file is unsigned and has to be signed again with your own Apple ID. It has no mail client and no assistant,
  and it may be added to a release later than the others.
- **Sign-in:** if a build comes without its own Google and Outlook clients, the app asks for your client file on the first
  sign-in (see the README).
- Keys are kept in a file on the device, not yet in the keychain of the operating system, and the folder has no encrypted
  volume of its own. Protect your device with disk encryption.
- Recurring events cannot be sent as Google or Outlook invitations yet.
- Kaboome is an experimental project and is not certified.

## [0.2.0] - 2026-12-30

Kaboome gets a new look on the desktop and the phone, a mail client, the assistant on Android, and Claude as a choice for
the assistant. It also closes privacy leaks of 0.1.0, in the assistant and in events shown with details: **please update
all your devices.** This section sums up everything since 0.1.0; the details are in the sections of the release candidates.

**Before you update:**
- Keep a backup of your Kaboome folder, and update **all** your devices. A device that stays on 0.1.0 stops syncing as
  soon as you set working hours on another one, because it does not know them.
- **From 0.1.0 you install this version by hand once**, over the existing app: 0.1.0 cannot look for updates. From
  0.2.0-rc.1 on, the Android app offers it to you. Desktop apps are always updated by hand.
- On Android there is no way back to an earlier version except uninstalling, and that deletes the app's data on the phone.
  So sync first, and have your recovery code at hand: with it, Kaboome gets everything that was synced from your calendar
  again.
- **Android says "App not installed"?** Then you probably have a test build from before 27 December 2026. Those were signed
  with temporary keys, so Android refuses the update. Sync, uninstall the app once, install 0.2.0 and add the phone again
  with "Add device" on another device, or with your recovery code. Later updates install normally.

### Security

- **Cloud models of Ollama are no longer used.** 0.1.0 and the release candidates up to 0.2.0-rc.2 listed them among the
  models on this computer if you had added one to Ollama. With such a model, every message sent your chat, your open tasks,
  your context files and your skills to ollama.com, and also whatever the assistant looked up: events of all your
  calendars, including those from other people, states, worked time and earlier chats. Kaboome did not say so. Now these
  models are not offered, and one chosen earlier is refused before anything is sent. (#145)
- The same versions sent requests to the local Ollama through a proxy set in `HTTP_PROXY`, `HTTPS_PROXY` or `ALL_PROXY`,
  unless `NO_PROXY` made an exception for this computer. Such a proxy could read the same contents. (#145)
- **Details of an event could reach a calendar you had not confirmed.** This concerns 0.1.0 and the release candidates
  up to 0.2.0-rc.3. You are affected if you showed an event with details in a calendar ("Also in calendar", or
  encryption off), and that calendar in Kaboome belonged to different Google or Outlook calendars: on two of your
  devices, or on one device because you switched it later. Title, time, place and notes were then written to the other
  calendar too. Its provider, and everyone it is shared with, could read them. Now the confirmation counts for exactly
  one calendar, and any other shows "Blocked". (#156)
  - **Update all your devices and let each one sync.** A device then removes the copies from the calendar it uses now.
    If it has been signed out of that calendar since, or you no longer use the device, delete them there by hand. What
    others have already read cannot be taken back.
  - **Every event you showed with details before the update appears as "Blocked" until you confirm it again**, also if
    you were not affected. Kaboome lists them. Invitations and events in a group's calendar stay as they are. As long as
    one device has an older version, the details may come and go.

### Added

**A new look and quicker ways** (#102)
- New colours, light or dark, a small month to jump to any day, an agenda, and a week above the calendar on the phone.
- Quick entry: type "Dentist Friday 14:00" and Kaboome offers day and time, with fixed rules on your device.
- "Plan the day", "Look back" at a week, and "Undo" after moving an event or choosing a day for a task.
- A new setup, a short tour, and settings in a place of their own.

**Planning**
- Working hours, if you want them. By default any free time will do, as before. (#93)
- Focus time by hand: it counts towards what you committed to that day and stays where you put it. (#98)
- "Keep this time" for your own events: the assistant does not move them, and the review warns if a change from the folder
  does. (#99)
- The settings show how focus time is planned. Changing it comes later. (#100)

**Assistant**
- On Android, with a model that runs on the phone and needs no internet afterwards (2.5 GB, downloaded once from Hugging
  Face when you ask for it; for 64-bit phones with about 6 GB of memory or more). (#97)
- On the desktop, Claude instead of the local model if you choose it in the list of models. A dialog says what then goes
  to Anthropic, and the chat always shows it. It needs Claude Code 2.1.295 or newer. As before, the assistant only
  proposes. (#97, #140, #141)
- `kb mcp`: programs such as Claude Desktop, Claude Code or Cursor can look things up in your calendar and suggest changes
  for the review, the latter only if you start it with `--allow-proposals`. Nothing is readable until you allow it, in the
  settings or with `kb mcp allow`, and Kaboome says who then sees what. (#148, #153)
- Answers show tables, headings, lists and code. A link shows its whole address and asks before it opens; images are not
  loaded. (#166)

**Mail** (optional, for Gmail, Outlook and IMAP)
- Read, search, archive and answer mails, insert free times from your calendar, start a task from a message. It needs a
  permission of its own, and nothing is sent before you press Send. (#94, #95)
- A view for meetings found in your mails, and a mail widget for Android. (#73, #96, #102)

**Groups and devices**
- Guests of an encrypted group event can suggest another title, time, place or notes; the host decides. (#68)
- "Add device" passes the Google client on in the QR code, so the phone needs no `client_secret_….json` of its own. The
  code to copy does not contain it. Both devices need this version: older ones refuse the QR code, but still take the
  code as text. (#149)

**Updates on Android**
- Kaboome looks for a new version once a day and offers to install it, after checking the file and its signature. You can
  turn this off; GitHub only sees your IP address and the app's version. (#91)

### Changed

- Encrypted entries, the normal case, no longer carry a lock. Entries the provider can read are marked instead. (#102)
- When a device meets an entry written by a newer version, it skips it, says so and syncs the rest. (#113)
- The Android app grows from about 28 to 54 MB, mostly because of the part that runs the assistant's model. (#97)

### Fixed

- After you change your personal key, a device that does not have the new key yet no longer stops syncing. (#87)
- When someone in a group acknowledges a reminder, it no longer falls silent for the others as well. (#85, #88)
- Devices that use different calendars of the same account no longer send an open invitation twice. (#83, #90)
- If Google or Outlook refuses access to one calendar, for example because its owner stopped sharing it, the others still
  get their "Blocked" entries, copies and invitations. What you delete or move in the refused one meanwhile waits until it
  is back. (#157)

### Known limitations

- **Hardly tried on real devices or accounts yet.** On a real phone, installing 0.2.0-rc.3 on Android has worked.
  Everything else that is new was tested automatically or with simulated data only. This includes the assistant on a
  phone; a complete sign-in to Claude, and Claude on macOS; real Gmail, Outlook, IMAP and SMTP accounts; the mail widget;
  and updating from within the app on Android. Your reports help.
- **Desktop builds are not signed.** macOS: right-click the app and choose Open on the first start. Windows: SmartScreen
  shows a warning.
- **iOS:** the file is unsigned and has to be signed again with your own Apple ID. It has no mail client and no assistant,
  and it may be added to a release later than the others.
- **Sign-in:** if a build comes without its own Google and Outlook clients, the app asks for your client file on the first
  sign-in (see the README).
- Keys are kept in a file on the device, not yet in the keychain of the operating system, and the folder has no encrypted
  volume of its own. Protect your device with disk encryption.
- Recurring events cannot be sent as Google or Outlook invitations yet.
- Kaboome is an experimental project and is not certified.

## [0.2.0-rc.3] - 2026-12-29

The third release candidate, for testing. It closes two ways in which the assistant's chats could leave your computer, and
adds focus time by hand, events that keep their time, and suggestions from guests. **If you use the assistant with
Ollama, please update**, from 0.1.0 as well. Kaboome offers this candidate to nobody: install it by hand, over any earlier
version. If you do, the Android app offers you 0.2.0 once it is out.

**Before you try it:**
- Keep a backup of your Kaboome folder, and update all your devices. Later versions will write entries that only this one
  and newer ones can read.
- On Android there is no way back to an earlier version except uninstalling, and that deletes the app's data on the phone.
  So sync first, and have your recovery code at hand: with it, Kaboome gets everything that was synced from your calendar
  again.
- Much of what is new has not been tried on a real device or account yet, see the list at the end.

### Security

- **Cloud models of Ollama are no longer used.** 0.1.0, 0.2.0-rc.1 and 0.2.0-rc.2 listed them among the models on this
  computer if you had added one to Ollama. With such a model, every message sent your chat, your open tasks, your context
  files and your skills to ollama.com, and also whatever the assistant looked up: events of all your calendars, including
  those from other people, states, worked time and earlier chats. Kaboome did not say so. Now these models are not
  offered, and one chosen earlier is refused before anything is sent. Their names usually end in `cloud`. (#145)
- 0.1.0, 0.2.0-rc.1 and 0.2.0-rc.2 sent requests to the local Ollama through a proxy set in `HTTP_PROXY`, `HTTPS_PROXY`
  or `ALL_PROXY`, unless `NO_PROXY` made an exception for this computer. Such a proxy could read the same contents.
  Kaboome no longer uses one for Ollama. (#145)

### Added

- Guests of an encrypted group event can suggest another title, time, place or notes. The host finds the suggestion
  in the review and accepts or rejects it, on the phone too. (#68)
- Focus time by hand: choose "Focus time" when creating something, or "Focus" in the quick entry. It counts towards what
  you committed to that day and stays where you put it. Focus time you created or moved can also be removed again. (#98)
- "Keep this time" for your own events: the assistant does not move them, and the review warns if a change from the folder
  does. They carry a lock in the calendar. You can still move them yourself. Edit such events only on updated devices:
  0.2.0-rc.2 and older drop the lock when they change the event. (#99)
- The settings show how focus time is planned: the break between two blocks, the shortest and longest block, and from
  which length on free time is announced. All devices plan with these values; a later version will let you change them,
  once all your devices can read them. (#100)

### Changed

- Claude for the assistant now needs Claude Code 2.1.295 or newer: with older ones it is not certain that Claude gets no
  tools other than Kaboome's. If yours is too old or does not say its version, the chat names the program, the version
  found and the one needed. If several are installed, for example an old one from npm, Kaboome uses the newest. (#141)
- Kaboome understands working hours that end on the next morning, for example 22:00 to 06:00, and plans with them. They
  cannot be set yet: a later version will offer them, once all your devices can read them. (#113)
- When a device meets an entry written by a newer version, it now skips it, says so and syncs the rest. Before, the whole
  sync stopped. (#113)
- Kaboome can show names of group members instead of only their addresses. Nobody can enter one yet: a later version will
  offer it, once all devices can read them. (#68)

### Not yet tested on a device

This is where your reports help most. All of it was tested automatically or with simulated data, but nobody has tried it
on a real device or account:

- **What is new here**: focus time by hand, "Keep this time", and suggestions between two real people in a group.
- **Ollama's cloud models**: tested with a stand-in for Ollama, not with a real Ollama account.
- From 0.2.0-rc.2, still open: the assistant on a phone; a complete sign-in to Claude, and Claude on Windows and macOS
  (the new check of its version included);
  real Gmail, Outlook, IMAP and SMTP accounts, and the mail widget on a real home screen.
- From 0.2.0-rc.1, still open: updating from within the app on Android, and the new look on different phones.

## [0.2.0-rc.2] - 2026-12-29

The second release candidate, for testing. It adds a mail client, the assistant on Android, and Claude as a choice for
the assistant on the desktop. All three are off until you turn them on, and the app for iOS has none of them yet.
Kaboome offers this candidate to nobody: install it by hand, over 0.2.0-rc.1 or 0.1.0. If you do, the Android app offers
you 0.2.0 once it is out.

**Before you try it:**
- Keep a backup of your Kaboome folder, and update all your devices.
- On Android there is no way back to an earlier version except uninstalling, and that deletes the app's data on the phone.
  So sync first, and have your recovery code at hand: with it, Kaboome gets everything that was synced from your calendar
  again.
- Much of what is new has not been tried on a real device or account yet, see the list at the end.

### Added

**Mail** (optional, for Gmail, Outlook and IMAP)
- Read and search the messages it has loaded, archive them, move them to the trash, mark them as read or unread, set a
  local reminder, or start a task from a message. This needs a permission of its own: mailboxes you connected only for
  invitations keep the narrow one. Message lists and opened texts stay encrypted on this device. For Gmail and Outlook
  you sign in again for it. That replaces the earlier sign-in to that provider on this device, together with its loaded
  messages and the suggestions that have no date yet. (#94)
- Write and answer mails. You can insert free times from your calendar, with a preview. Nothing is sent before you press
  Send. IMAP accounts use an SMTP server that you enter. (#95)
- The Android mail widget can start archiving a message; Kaboome shows sender and subject and asks first. The
  button only appears with full access to the mailbox and with the list of the latest mails turned on. (#96)

**Assistant**
- The assistant on Android, with a model that runs on the phone and needs no internet. It is downloaded from Hugging Face
  when you ask for it (2.5 GB). For 64-bit phones with about 6 GB of memory or more. What it proposes waits for your review
  on the phone. (#97)
- Claude for the assistant on the desktop, instead of the local model. It is off by default: a dialog says what then
  goes to Anthropic, and the chat always shows it. It needs Claude Code on the computer; you sign in from Kaboome. As
  before, the assistant only proposes. (#97)

### Changed

- The Android app grows from about 28 to 54 MB, mostly because of the part that runs the assistant's model. (#97)
- The file for iOS may be added to a release later than the others. (#129)

### Not yet tested on a device

This is where your reports help most. All of it was tested automatically or with simulated data, but nobody has tried it
on a real device or account:

- **The assistant on a phone**: the download, how fast it answers, how much memory it needs, and whether the phone's GPU
  works with it. The model is small and makes mistakes, for example with dates; check what it proposes.
- **Claude**: a complete sign-in from Kaboome, and everything about it on Windows and macOS.
- **Mail**: real Gmail, Outlook, IMAP and SMTP accounts, and the widget on a real home screen.
- From 0.2.0-rc.1, still open: updating from within the app on Android, and the new look on different phones.

## [0.2.0-rc.1] - 2026-12-29

A release candidate, for testing. Kaboome gets a new look on the desktop and the phone, a setup that takes you by the hand,
and a view for meetings from your mails. On Android it can now update itself. Kaboome offers this candidate to nobody:
install it by hand. If you do, the Android app offers you 0.2.0 once it is out.

**Before you try it:**
- Keep a backup of your Kaboome folder, and update all your devices.
- On Android there is no way back to 0.1.0 except uninstalling, and that deletes the app's data on the phone. So sync
  first, and have your recovery code at hand: with it, Kaboome gets everything that was synced from your calendar again.

### Added

- Light, dark, or as the system says: a choice per device. (#102)
- An agenda: the next two weeks as a list. (#102)
- A small month to jump to any day; on the phone also the week above the calendar, which can be swiped. (#102)
- Quick entry: type "Dentist Friday 14:00" and Kaboome offers day and time. This works on your device, with fixed rules
  and without a model. Events, tasks and states share one short form; everything else is behind "More options". (#102)
- An event first shows at a glance; editing it is one step further. Reminders 10 or 30 minutes or a day before can be
  chosen with a tap. (#102)
- "Plan the day": choose the tasks for a day and see how they compare with your appointments. (#102)
- Working hours, if you want them: focus time then only lies within the days and hours you choose, on all your devices,
  and Kaboome does not call for work outside them. By default any free time will do, as before. Update all your devices:
  version 0.1 does not know this setting. (#93)
- "Look back": what you worked on in a week, and focus time that passed unused. (#102)
- A mail widget for Android, in three sizes: see which invitations wait, and join meetings. In the large size you can
  add, update, remove or decline an invitation right there, next to the address of its sender. That takes effect at
  once, without the review, and no reply is sent. (#73, #102)
- If you turn it on, the mail widget also lists your latest mails with sender and subject. Anyone who can see your home
  screen can read them; it is off by default. (#73)
- A Mail view for what Kaboome finds in mails: connected mailboxes, invitations from files, and meeting links that still
  need a time. It is not a mail program; mails are not kept, and what is found waits in the review as before. Only the
  large mail widget decides directly. (#102)
- A new setup: note the code, connect a calendar, name a first task. A short tour follows; it can be opened again from
  the account menu. (#102)
- "+" beside "Calendars" adds a Google or Outlook calendar and goes right on to its sign-in, joins a group, or adds a
  context calendar. (#102)
- "Undo" after moving an event or choosing a day for a task. (#102)
- Android: Kaboome looks for a new version once a day and offers to install it, with the release notes. It checks the
  file and its signature first. You can turn this off in the settings under *General*; GitHub only sees your IP address
  and the app's version. (#91)

**Installing on Android:** the APK does not come from a store, so Android asks for permission once per app that
installs it. For the first installation that is your browser or file manager. For updates it is Kaboome itself:
*Settings → Apps → Kaboome → Install unknown apps → Allow*. The app shows the way when you install the first update.
Version 0.1.0 has no updater yet: install the next version by hand once, over the existing app.

### Changed

- A new look: new colours for light and dark, clearer buttons and fields, and the typeface Figtree, which is part of
  the app (nothing is loaded from a font service). Calendars get new colours, also in the Android widget. (#102)
- New editors for events, tasks and states, with their own pickers for day and time. A custom repetition is described in
  words, with its first dates. On the phone, dialogs come from below. (#102)
- Settings have a place of their own: language, appearance, reminders, calendars, devices and keys. The side bar only
  keeps the month, the calendars to show, and the sync. Search shows what is coming up first. (#102)
- The Android calendar widget in the new look, light and dark, in three sizes: the date with what comes next, the date
  with the agenda, or the coming week above it. A day of the week scrolls the agenda there, "+" adds an event. (#102)
- Encrypted entries, the normal case, no longer carry a lock. Entries the provider can read are marked instead. (#102)
- The calendar is easier to read: soft colours with dark text, states as a bar over their days. Tasks and
  assistant share one panel beside it. On the phone, calendar and tasks are in a bar at the bottom. (#102)

### Fixed

- "Later" in the task list shows tasks with a day first, as intended.
- Buttons of days outside the view no longer cover the time column.
- The shortcuts "e" and "c" no longer type their letter into the title of the new entry.
- After you change your personal key, a device that does not have the new key yet no longer stops syncing, and it no
  longer overwrites which reminders and repeating tasks you already dealt with. (#87)
- When someone in a group acknowledges a reminder, for example the host of an event, it no longer falls silent for the
  others as well. (#85, #88)
- Devices that use different calendars of the same account no longer send an open invitation twice: one calendar sends
  it, and Kaboome tells you if a change cannot reach the guests from the device you are on. Update all your devices.
  (#83, #90)

### Not yet tested on a device

This is where your reports help most. All of it was tested automatically or with simulated data, but nobody has tried it
on a real device or account:

- **Updating from within the app** on Android: the download, Android's permission, and the installation.
- **The mail widget** on a real home screen, and its links into Gmail, Outlook and other mail apps.
- **The new look on a phone**: gestures, the back button, and the calendar widget in different launchers.
- **Mailboxes**: finding invitations in a real Gmail, Outlook or IMAP inbox.

## [0.1.0] - 2026-12-27

The first public version of the rebuilt, local-first Kaboome: a calendar that reserves focus time for the tasks you
commit to and syncs through your own Google or Outlook calendar. What you create in it is encrypted on your device;
by default the provider only sees `Blocked`. This is an early version, so keep a backup of your Kaboome folder.

### Added

**Planning**
- A task list by category. Drag a task onto a day, and Kaboome reserves focus time for it around your events.
- Recurring tasks, checklists, states such as *sick* or *away*, and reminders that repeat until you answer them.
- Groups: a shared, encrypted task list and calendar for a household or a couple, joined by QR code.
- A local assistant (desktop, needs [Ollama](https://ollama.com)). It proposes, you approve. If Ollama is missing or
  not running, the chat now says so and helps to install or start it. (#38)

**Calendars and sync**
- Any number of Google and Outlook calendars in one view, on several devices, also offline.
- Setup leads you through connecting your personal calendar. Until then Kaboome keeps your entries on the device
  instead of reporting sync errors. (#37)
- Put one event into several of your own calendars, as busy time only or with its details. (#71)

**Guests and invitations**
- Guests on your own events, suggested from your calendars and, if you turn it on, from Google contacts or the people
  you work with in Outlook. (#72)
- Invitations through Google or Outlook: open (title and time, optionally place and notes) or neutral (titled only
  "Kaboome"). Kaboome shows who will see what before anything is sent, and the answers come back into the event. (#74, #81)
- Encrypted invitations for some members of a group. The others only see that you are busy. (#77, #81, #84)

**Meetings**
- Join links for Zoom, Webex, Google Meet and Teams are recognized, with meeting ID and dial-in numbers. (#51, #58)
- On Android, meetings open in the installed meeting app, otherwise in the browser. (#52)
- Desktop: import invitations from ICS and EML files, or let Kaboome look for them in a mailbox (IMAP, Gmail or
  Outlook; optional and read-only). Every invitation waits for your
  approval. (#53, #54, #55, #56, #80)

**Android widget**
- The agenda scrolls through the whole planning horizon, and tapping an event shows its details. (#76)

### Changed

- Past entries are darker, and the assistant's input has more room. (#32)
- After signing in, the browser shows a proper page that says whether it worked. (#43)
- The Google setup guide explains which links Google asks for before an app can be published. (#41)

### Fixed

- Android: scanning a QR code no longer crashes the app, and the file with your Google client can be selected. (#63)
- A damaged record in the calendar no longer stops the sync.
- Android: the system backup no longer copies the Kaboome folder and its keys to Google Drive.

### Known limitations

- **Desktop builds are not signed.** macOS: right-click the app and choose Open on the first start. Windows:
  SmartScreen shows a warning.
- **Android:** the APK is for sideloading. From this version on it is signed with a permanent key, so later releases
  install as updates. Nightly builds from before 0.1.0 had throwaway keys: uninstall such a build once before you
  install this version. That deletes the data on that phone, so sync first.
- **iOS:** the file is unsigned and has to be signed again with your own Apple ID (Sideloadly, AltStore). Runners for
  this build are scarce, so the file can be missing from a release.
- **Sign-in:** if a build comes without its own Google and Outlook clients, the app asks for your client file on the
  first sign-in (see the README).
- Keys are kept in a file on the device, not yet in the keychain of the operating system, and the folder has no
  encrypted volume of its own. Protect your device with disk encryption.
- Recurring events cannot be sent as Google or Outlook invitations yet.
- If a second device is connected to a different calendar of the same account, it can send open invitations again.
  Choose the same calendar on every device. (#83)
- When the host of a group event acknowledges a reminder, it may fall silent for the guests as well. (#85)
- Reading invitations from a mailbox (IMAP, Gmail, Outlook) has not been tested with real accounts yet.
- Kaboome is an experimental project and is not certified.

[Unreleased]: https://github.com/kaboome-org/kaboome/compare/v0.5.0...HEAD
[0.5.0]: https://github.com/kaboome-org/kaboome/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/kaboome-org/kaboome/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/kaboome-org/kaboome/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/kaboome-org/kaboome/compare/v0.1.0...v0.2.0
[0.2.0-rc.3]: https://github.com/kaboome-org/kaboome/compare/v0.2.0-rc.2...v0.2.0-rc.3
[0.2.0-rc.2]: https://github.com/kaboome-org/kaboome/compare/v0.2.0-rc.1...v0.2.0-rc.2
[0.2.0-rc.1]: https://github.com/kaboome-org/kaboome/compare/v0.1.0...v0.2.0-rc.1
[0.1.0]: https://github.com/kaboome-org/kaboome/releases/tag/v0.1.0
