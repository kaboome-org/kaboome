//! Messages for people (errors, review labels) in English (default) or German.
//!
//! One table holds every message in both languages, so they cannot drift apart.
//! Code uses `t!("key", name = value)`; `{name}` in the text is filled in. The
//! language is process-wide: the app sets it from its UI setting, the CLI from
//! the environment (`KABOOME_LANG`, else `LANG`).
//!
//! Not translated on purpose: what Kaboome writes into calendars ("Blocked",
//! the link text). Devices with different languages would otherwise keep
//! rewriting each other's entries.

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    De,
}

static LANG: AtomicU8 = AtomicU8::new(0);

pub fn set_lang(lang: Lang) {
    LANG.store(lang as u8, Ordering::Relaxed);
}

pub fn lang() -> Lang {
    if LANG.load(Ordering::Relaxed) == Lang::De as u8 { Lang::De } else { Lang::En }
}

impl Lang {
    /// "de", "de_DE.UTF-8", "de-AT" … → German; anything else → English.
    pub fn parse(s: &str) -> Lang {
        if s.trim().to_ascii_lowercase().starts_with("de") { Lang::De } else { Lang::En }
    }

    /// `KABOOME_LANG`, else `LC_ALL`, else `LANG`; English if none is set.
    pub fn from_env() -> Lang {
        ["KABOOME_LANG", "LC_ALL", "LANG"]
            .iter()
            .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
            .map_or(Lang::En, |v| Lang::parse(&v))
    }
}

/// The message for `key` in the current language, `{name}` placeholders filled in.
/// Unknown keys come back as they are (and fail the test below).
pub fn tr(key: &str, args: &[(&str, String)]) -> String {
    let text =
        MESSAGES.iter().find(|(k, ..)| *k == key).map_or(key, |(_, en, de)| if lang() == Lang::De { de } else { en });
    let mut out = text.to_owned();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

/// Name of a Kaboome calendar for people when no name is known: "Personal" /
/// "Privat" for the private one, else its id. Prefer `Vault::account_label`.
pub fn account_name(a: crate::model::Account) -> String {
    if a.is_private() { tr("account.private", &[]) } else { a.as_str().to_owned() }
}

/// `t!("vault.exists", path = p.display())`
#[macro_export]
macro_rules! t {
    ($key:literal $(, $name:ident = $val:expr)* $(,)?) => {
        $crate::i18n::tr($key, &[$((stringify!($name), ($val).to_string())),*])
    };
}

/// (key, English, German)
const MESSAGES: &[(&str, &str, &str)] = &[
    ("account.private", "Personal", "Privat"),
    // Vault
    ("vault.exists", "{path} already exists", "{path} existiert bereits"),
    ("vault.accounts", "calendar list unreadable: {error}", "Kalenderliste nicht lesbar: {error}"),
    (
        "vault.accountName",
        "A calendar needs a name (at most 80 characters)",
        "Ein Kalender braucht einen Namen (höchstens 80 Zeichen)",
    ),
    (
        "vault.privateRequired",
        "The personal calendar is required and cannot be removed",
        "Der private Kalender ist Pflicht und kann nicht entfernt werden",
    ),
    (
        "vault.invitationsKept",
        "{n} invitation(s) sent from {account} stay with the guests, but Kaboome no longer changes or cancels them. The events are now encrypted in your personal calendar with “Nobody notified”.",
        "{n} Einladung(en) aus {account} bleiben bei den Gästen, aber Kaboome ändert sie nicht mehr und sagt sie nicht mehr ab. Die Termine stehen jetzt verschlüsselt in deinem privaten Kalender mit „Niemand benachrichtigt“.",
    ),
    ("vault.accountStillSignedIn", "Sign this calendar out first", "Diesen Kalender zuerst abmelden"),
    (
        "vault.otherVersion",
        "This folder belongs to another version of Kaboome. Open Kaboome once, then restart the program that wanted to use it.",
        "Dieser Ordner gehört zu einer anderen Version von Kaboome. Öffne Kaboome einmal und starte dann das Programm neu, das ihn verwenden wollte.",
    ),
    (
        "vault.missing",
        "not a Kaboome folder: {path} is missing (run `kb init` first)",
        "kein Kaboome-Ordner: {path} fehlt (erst `kb init`)",
    ),
    (
        "vault.badPlanner",
        "Please choose times in steps of 15 minutes, the longest focus block at least as long as the shortest",
        "Bitte Zeiten in Schritten von 15 Minuten wählen, den längsten Fokusblock mindestens so lang wie den kürzesten",
    ),
    (
        "vault.countAmount",
        "Only counters take an amount, and at most 1000 at once",
        "Nur Zähler nehmen eine Menge an, höchstens 1000 auf einmal",
    ),
    (
        "vault.focusLength",
        "Focus time takes at least 15 minutes and at most a day",
        "Fokuszeit dauert mindestens 15 Minuten und höchstens einen Tag",
    ),
    (
        "vault.focusPast",
        "This time is over. Log what you worked on instead",
        "Diese Zeit ist vorbei. Trag stattdessen nach, woran du gearbeitet hast",
    ),
    (
        "vault.focusOverlap",
        "There is focus time of your own at that time already. Move that one, or choose another time",
        "Zu dieser Zeit liegt schon eigene Fokuszeit. Verschiebe sie oder wähle eine andere Zeit",
    ),
    (
        "vault.focusNotHeld",
        "Only focus time you created or moved yourself can be removed. The rest follows your tasks",
        "Nur Fokuszeit, die du selbst angelegt oder verschoben hast, lässt sich entfernen. Die übrige richtet sich nach deinen Aufgaben",
    ),
    ("vault.settings", "Settings: {error}", "Einstellungen: {error}"),
    ("vault.snapshotBroken", "Snapshot {path} is damaged: {error}", "Snapshot {path} beschädigt: {error}"),
    ("vault.pendingData", "{what} has unreviewed changes in data/", "{what} hat ungeprüfte Änderungen in data/"),
    (
        "vault.pendingFolder",
        "“{what}” has unreviewed changes in the folder",
        "„{what}“ hat ungeprüfte Änderungen im Ordner",
    ),
    (
        "vault.fileMistake",
        "The file {path} has a mistake in it ({error}). Correct it, or reject it in the review",
        "Die Datei {path} enthält einen Fehler ({error}). Korrigiere sie oder lehne sie in der Prüfung ab",
    ),
    ("vault.uidElsewhere", "UID {uid} already exists in {other}", "UID {uid} gibt es schon in {other}"),
    ("vault.uidTaken", "UID {uid} is already taken", "UID {uid} ist bereits vergeben"),
    (
        "vault.invalidOnlyReject",
        "{key} is invalid and can only be discarded",
        "{key} ist ungültig und kann nur abgelehnt werden",
    ),
    (
        "vault.plaintextNeedsConfirm",
        "{key} would go to Google in plain text; that needs an explicit confirmation",
        "{key} würde im Klartext zu Google gehen; dafür ist eine ausdrückliche Bestätigung nötig",
    ),
    (
        "vault.moveBetweenFolders",
        "Moving between folders only works in the folder itself",
        "Verschieben zwischen Ordnern geht nur über den Ordner selbst",
    ),
    ("vault.notFound", "{uid} does not exist", "{uid} gibt es nicht"),
    (
        "vault.changedSinceShown",
        "A change was edited or decided in the meantime. Nothing was done; please look at it again.",
        "Eine Änderung wurde inzwischen bearbeitet oder entschieden. Es ist nichts passiert; bitte sieh sie dir noch einmal an.",
    ),
    ("vault.noPendingChange", "no pending change {key}", "keine offene Änderung {key}"),
    (
        "vault.notRegularFile",
        "not a regular file (symlinks are not allowed)",
        "keine normale Datei (Symlinks sind nicht erlaubt)",
    ),
    ("vault.tooLarge", "larger than {kib} KiB", "größer als {kib} KiB"),
    ("vault.notUtf8", "not valid UTF-8", "kein gültiges UTF-8"),
    (
        "vault.routineNotOnDay",
        "“{title}” is a repeating task and has no time on {day}. Nothing was changed",
        "„{title}“ ist eine wiederkehrende Aufgabe und hat am {day} keinen Termin. Nichts wurde geändert",
    ),
    (
        "vault.routineNeedsDay",
        "“{title}” is a repeating task: check off one of its days, not all of it",
        "„{title}“ ist eine wiederkehrende Aufgabe: Hake einen ihrer Tage ab, nicht die ganze Aufgabe",
    ),
    ("vault.taskNotFound", "This task does not exist (anymore)", "Diesen Task gibt es nicht (mehr)"),
    (
        "vault.notOwnEventLines",
        "Only checklists of Kaboome's own events can be checked off; events from Google or Outlook are read-only here",
        "Nur Checklisten eigener Kaboome-Termine lassen sich abhaken; Termine aus Google oder Outlook sind hier nur lesbar",
    ),
    (
        "vault.lineNotFound",
        "This checklist line does not exist (anymore)",
        "Diese Zeile der Checkliste gibt es nicht (mehr)",
    ),
    (
        "vault.remainingRecurring",
        "A recurring task has the same effort every time; change it in the task",
        "Eine wiederkehrende Aufgabe hat jedes Mal denselben Aufwand; im Task ändern",
    ),
    (
        "vault.remainingPositive",
        "What is left must be more than zero; otherwise mark the task done",
        "Was übrig ist, muss mehr als null sein; sonst die Aufgabe abhaken",
    ),
    ("vault.taskDone", "This task is already done", "Dieser Task ist schon erledigt"),
    (
        "vault.notOwnEvent",
        "Only Kaboome's own events can be checked off",
        "Nur Kaboomes eigene Termine lassen sich abhaken",
    ),
    (
        "vault.blockNotMissed",
        "Only a planned block that is over can be confirmed",
        "Nur ein vergangener geplanter Block lässt sich nachträglich bestätigen",
    ),
    ("vault.timezone", "Time zone {tz}: {error}", "Zeitzone {tz}: {error}"),
    // Items (files in data/)
    ("item.noEntry", "contains neither VEVENT nor VTODO", "weder VEVENT noch VTODO enthalten"),
    ("item.multiple", "more than one entry per file", "mehr als ein Eintrag pro Datei"),
    ("item.wrongPlace", "belongs in {want}, but is in {have}", "gehört nach {want}, liegt aber in {have}"),
    ("item.uidMissing", "UID is missing", "UID fehlt"),
    (
        "item.uidInvalid",
        "UID {uid} is empty or contains characters that are not allowed",
        "UID {uid} ist leer oder enthält unerlaubte Zeichen",
    ),
    (
        "vault.commitRecurring",
        "recurring tasks belong to their days already",
        "Wiederkehrende Aufgaben gehören schon zu ihren Tagen",
    ),
    ("vault.focusBlockNotOnDay", "that focus block is not on that day", "Dieser Fokusblock liegt nicht an diesem Tag"),
    (
        "vault.splitSteps",
        "every step needs a title and an effort",
        "Jeder Schritt braucht einen Titel und einen Aufwand",
    ),
    (
        "vault.logSpan",
        "work can only be logged for a time that is over and at least a minute long",
        "Arbeit lässt sich nur für eine vergangene Zeit von mindestens einer Minute nachtragen",
    ),
    ("item.rule", "invalid X-KABOOME-RULE {value}", "ungültige X-KABOOME-RULE {value}"),
    ("item.goal", "invalid X-KABOOME-GOAL {value}", "ungültiges X-KABOOME-GOAL {value}"),
    ("item.also", "invalid X-KABOOME-ALSO {value}", "ungültiges X-KABOOME-ALSO {value}"),
    ("item.invite", "invalid X-KABOOME-INVITE {value}", "ungültiges X-KABOOME-INVITE {value}"),
    ("item.inviteNoGuests", "an invitation needs guests", "eine Einladung braucht Gäste"),
    (
        "item.inviteRecurring",
        "recurring events cannot be sent as invitations yet",
        "Serientermine lassen sich noch nicht als Einladung verschicken",
    ),
    ("field.invite", "Invitation", "Einladung"),
    ("value.invitePrivate", "nobody notified", "niemand benachrichtigt"),
    (
        "value.inviteOpen",
        "OPEN: provider and guests see title, time, guests",
        "OFFEN: Anbieter und Gäste sehen Titel, Zeit, Gäste",
    ),
    (
        "value.inviteOpenDetails",
        "OPEN: provider and guests see title, time, guests, location, notes",
        "OFFEN: Anbieter und Gäste sehen Titel, Zeit, Gäste, Ort, Notizen",
    ),
    (
        "value.inviteNeutral",
        "NEUTRAL: provider and guests see time and guests",
        "NEUTRAL: Anbieter und Gäste sehen Zeit und Gäste",
    ),
    ("item.priority", "PRIORITY must be 0–9", "PRIORITY muss 0–9 sein"),
    ("item.startBeforeDue", "DTSTART must be before DUE", "DTSTART muss vor DUE liegen"),
    (
        "item.recurringWindow",
        "A recurring task needs a window: DTSTART and DUE",
        "Eine wiederkehrende Aufgabe braucht ein Zeitfenster: DTSTART und DUE",
    ),
    (
        "item.timeOfDayNeedsRecurring",
        "A reminder at a time of day (⏰10:00) needs a recurring task; otherwise give a date (⏰2027-01-13T10:00)",
        "Eine Erinnerung zur Uhrzeit (⏰10:00) braucht eine wiederkehrende Aufgabe; sonst mit Datum (⏰2027-01-13T10:00)",
    ),
    ("item.tick", "X-KABOOME-TICKS: invalid entry {value}", "X-KABOOME-TICKS: ungültiger Eintrag {value}"),
    // Checklists in task notes
    ("chip.at", "⏰ {at}", "⏰ {at}"),
    ("chip.idle", "⏰ every {time} without a check", "⏰ alle {time} ohne Haken"),
    ("chip.from", "⏰ from {at}, every {time}", "⏰ ab {at}, alle {time}"),
    ("chip.target", "⏰ {count} by {at}", "⏰ {count} bis {at}"),
    ("chip.afterStart", "{time} after the day starts", "{time} nach Tagesbeginn"),
    ("chip.beforeDue", "{time} before due", "{time} vor Fälligkeit"),
    ("chip.beforeDueAt", "{time} before due, {at}", "{time} vor Fälligkeit, {at}"),
    ("reminder.idle", "{line}: nothing checked off for {time}", "{line}: seit {time} nichts abgehakt"),
    ("reminder.behind", "{line}: {count} of {target} so far", "{line}: bisher {count} von {target}"),
    ("reminder.open", "{line} is still open", "{line} ist noch offen"),
    ("reminder.starts", "starts in {time}", "beginnt in {time}"),
    ("reminder.lineBeforeStart", "{line}: before it starts, in {time}", "{line}: vor Beginn, in {time}"),
    ("reminder.startsNow", "starts now", "beginnt jetzt"),
    ("reminder.started", "has started", "hat begonnen"),
    ("reminder.due", "{line}: due in {time}", "{line}: fällig in {time}"),
    ("checklist.error", "Notes, line {line}: {error}", "Notizen, Zeile {line}: {error}"),
    (
        "checklist.badReminder",
        "{token} is not a reminder (e.g. ⏰90m, ⏰18:00, ⏰3@10:00, ⏰-2dT09:00)",
        "{token} ist keine Erinnerung (z. B. ⏰90m, ⏰18:00, ⏰3@10:00, ⏰-2dT09:00)",
    ),
    (
        "checklist.targetNeedsCounter",
        "{token}: a target needs a counter like [0/8]",
        "{token}: ein Ziel braucht einen Zähler wie [0/8]",
    ),
    ("checklist.noLabel", "the line has no text", "die Zeile hat keinen Text"),
    ("item.endMissing", "DTEND is missing", "DTEND fehlt"),
    ("item.endAfterStart", "DTEND must not be before DTSTART", "DTEND darf nicht vor DTSTART liegen"),
    ("item.transp", "unknown TRANSP {value}", "unbekanntes TRANSP {value}"),
    ("item.blockTask", "worked block without RELATED-TO", "gearbeiteter Block ohne RELATED-TO"),
    ("item.blockStatus", "unknown X-KABOOME-STATUS {value}", "unbekannter X-KABOOME-STATUS {value}"),
    (
        "item.eventFolder",
        "Events belong in calendars/privat/ or calendars/beruflich/",
        "Events gehören nach calendars/privat/ oder calendars/beruflich/",
    ),
    ("item.origin", "unknown origin {value}", "unbekannter Ursprung {value}"),
    ("item.rrule", "RRULE: {error}", "RRULE: {error}"),
    ("item.component", "component {name} is not supported", "Komponente {name} wird nicht unterstützt"),
    ("item.bool", "{name} must be TRUE or FALSE, not {value}", "{name} muss TRUE oder FALSE sein, nicht {value}"),
    ("item.account", "unknown account {value}", "unbekannter Account {value}"),
    ("item.duration", "{name}: invalid duration {value}", "{name}: ungültige Dauer {value}"),
    ("item.time", "{name}: invalid time {value}", "{name}: ungültiger Zeitpunkt {value}"),
    // iCalendar text
    ("ics.line", "Line {line}: {message}", "Zeile {line}: {message}"),
    ("ics.twoRoots", "more than one root component", "mehr als eine Wurzelkomponente"),
    ("ics.endWithoutBegin", "END without BEGIN", "END ohne BEGIN"),
    ("ics.endMismatch", "END:{end} closes BEGIN:{begin}", "END:{end} schließt BEGIN:{begin}"),
    ("ics.propOutside", "property outside a component", "Property außerhalb einer Komponente"),
    ("ics.neverClosed", "BEGIN:{name} is never closed", "BEGIN:{name} wird nie geschlossen"),
    ("ics.empty", "empty document", "leeres Dokument"),
    ("ics.colon", "colon is missing", "Doppelpunkt fehlt"),
    ("ics.propName", "invalid property name {name}", "ungültiger Property-Name {name}"),
    ("ics.param", "invalid parameter {param}", "ungültiger Parameter {param}"),
    // Recurrence rules
    ("rrule.partNoEq", "RRULE part without '=': {part}", "RRULE-Teil ohne '=': {part}"),
    ("rrule.freq", "FREQ={value} is not supported", "FREQ={value} wird nicht unterstützt"),
    ("rrule.interval", "INTERVAL must be ≥ 1", "INTERVAL muss ≥ 1 sein"),
    ("rrule.count", "COUNT must be ≥ 1", "COUNT muss ≥ 1 sein"),
    ("rrule.until", "UNTIL={value} is not a valid time", "UNTIL={value} ist kein gültiger Zeitpunkt"),
    ("rrule.byday", "BYDAY={value} is not supported", "BYDAY={value} wird nicht unterstützt"),
    ("rrule.part", "RRULE part {part} is not supported", "RRULE-Teil {part} wird nicht unterstützt"),
    ("rrule.freqMissing", "FREQ is missing", "FREQ fehlt"),
    ("rrule.bydayWeekly", "BYDAY is only supported with FREQ=WEEKLY", "BYDAY wird nur mit FREQ=WEEKLY unterstützt"),
    ("rrule.monthDay", "BYMONTHDAY={value} is not a day of the month", "BYMONTHDAY={value} ist kein Monatstag"),
    (
        "rrule.monthlyOnly",
        "BYMONTHDAY and BYDAY with a number only work alone with FREQ=MONTHLY",
        "BYMONTHDAY und BYDAY mit Zahl gehen nur einzeln mit FREQ=MONTHLY",
    ),
    ("rrule.daily", "Daily", "Täglich"),
    ("rrule.everyDays", "Every {n} days", "Alle {n} Tage"),
    ("rrule.weekdays", "Every weekday (Monday to Friday)", "Jeden Werktag (Montag bis Freitag)"),
    ("rrule.weeklyOn", "Weekly on {days}", "Wöchentlich am {days}"),
    ("rrule.everyWeeksOn", "Every {n} weeks on {days}", "Alle {n} Wochen am {days}"),
    ("rrule.monthlyOn", "Monthly {on}", "Monatlich {on}"),
    ("rrule.everyMonthsOn", "Every {n} months {on}", "Alle {n} Monate {on}"),
    ("rrule.onDay", "on day {day}", "am {day}."),
    ("rrule.onNth", "on the {nth} {day}", "am {nth} {day}"),
    ("rrule.ordinals", "first,second,third,fourth,fifth,last", "ersten,zweiten,dritten,vierten,fünften,letzten"),
    ("rrule.yearlyOn", "Annually on {date}", "Jährlich am {date}"),
    ("rrule.everyYearsOn", "Every {n} years on {date}", "Alle {n} Jahre am {date}"),
    ("rrule.times", ", {n} times", ", {n}-mal"),
    ("rrule.until.text", ", until {date}", ", bis {date}"),
    (
        "date.months",
        "January,February,March,April,May,June,July,August,September,October,November,December",
        "Januar,Februar,März,April,Mai,Juni,Juli,August,September,Oktober,November,Dezember",
    ),
    ("date.monthDay", "{month} {day}", "{day}. {month}"),
    // Review fields
    ("field.type", "Type", "Typ"),
    ("field.title", "Title", "Titel"),
    ("field.account", "Account", "Account"),
    ("field.time", "Time", "Zeit"),
    ("field.location", "Location", "Ort"),
    ("field.description", "Description", "Beschreibung"),
    ("field.repeat", "Repeat", "Wiederholung"),
    ("field.goal", "Goal", "Ziel"),
    ("value.goal", "enough on {days} of 7 days a week", "genügt an {days} von 7 Tagen der Woche"),
    ("field.transp", "Availability", "Belegung"),
    ("field.attendees", "Attendees", "Teilnehmer"),
    ("field.atGoogle", "At Google", "Bei Google"),
    ("field.priority", "Priority", "Priorität"),
    ("field.effort", "Effort", "Aufwand"),
    ("field.category", "Category", "Kategorie"),
    ("field.day", "Day", "Tag"),
    ("field.focusBlock", "Focus block", "Fokusblock"),
    ("field.rules", "Rules", "Regeln"),
    ("field.earliest", "Not before", "Frühestens"),
    ("field.deadline", "Deadline", "Deadline"),
    ("field.status", "Status", "Status"),
    ("field.task", "Task", "Task"),
    ("field.pinned", "Pinned", "Fixiert"),
    ("field.worked", "Worked", "Gearbeitet"),
    ("field.checked", "Checked off", "Abgehakt"),
    ("field.also", "Also in", "Auch in"),
    ("value.event", "Event", "Termin"),
    ("value.task", "Task", "Task"),
    ("value.block", "Block", "Block"),
    ("value.focus", "Focus time", "Fokuszeit"),
    ("value.state", "State", "Zustand"),
    ("value.untilFurther", "until further notice", "bis auf Weiteres"),
    ("value.nativeGoogle", "native Google event", "nativer Google-Termin"),
    ("value.encrypted", "encrypted", "verschlüsselt"),
    ("value.plaintext", "PLAIN TEXT", "KLARTEXT"),
    ("value.alsoBusy", "{account}: busy", "{account}: belegt"),
    ("value.alsoDetails", "{account}: PLAIN TEXT (details)", "{account}: KLARTEXT (Details)"),
    ("value.none", "none", "keine"),
    ("value.accepted", "accepted", "zugesagt"),
    ("value.declined", "declined", "abgesagt"),
    ("value.tentative", "maybe", "vielleicht"),
    ("value.noAnswer", "no answer yet", "noch keine Antwort"),
    ("value.optional", "optional", "optional"),
    ("value.done", "done", "erledigt"),
    ("value.open", "open", "offen"),
    ("value.planned", "planned", "geplant"),
    ("value.running", "running", "läuft"),
    ("value.worked", "worked", "gearbeitet"),
    ("value.yes", "yes", "ja"),
    ("value.busy", "busy", "belegt"),
    ("value.free", "free", "frei"),
    (
        "date.weekdays",
        "Monday,Tuesday,Wednesday,Thursday,Friday,Saturday,Sunday",
        "Montag,Dienstag,Mittwoch,Donnerstag,Freitag,Samstag,Sonntag",
    ),
    ("date.format", "%Y-%m-%d", "%d.%m.%Y"),
    // Sync
    (
        "sync.notHost",
        "only the host changes this group event; answer it, or suggest another title, time, location or notes",
        "diesen Gruppentermin ändert nur, wer ihn ausrichtet; bitte antworten oder Titel, Zeit, Ort oder Notizen vorschlagen",
    ),
    (
        "standing.freeBusyRefused",
        "“{account}” does not let Kaboome see when guests are free, so this is off now; meetings are set up without it. The permission may be missing: see the setup guide",
        "„{account}“ lässt Kaboome nicht sehen, wann Gäste frei sind; das ist jetzt aus, Termine werden ohne diese Angabe gesetzt. Vielleicht fehlt die Berechtigung: siehe Einrichtungsanleitung",
    ),
    (
        "sync.inviteCancelled",
        "the invitation for {when} was cancelled in the calendar; the event stays here with “Nobody notified”",
        "die Einladung für {when} wurde im Kalender abgesagt; der Termin bleibt hier mit „Niemand benachrichtigt“",
    ),
    (
        "sync.inviteElsewhere",
        "the invitation for {when} was sent from another calendar; the guests hear of changes only through a device that uses that calendar",
        "die Einladung für {when} wurde aus einem anderen Kalender verschickt; Änderungen erfahren die Gäste nur über ein Gerät, das diesen Kalender nutzt",
    ),
    ("sync.mirrorNotEvent", "copy {id} is not a calendar event", "Kopie {id} ist kein Kalendertermin"),
    (
        "sync.mirrorReadOnly",
        "{uid}: events of this calendar can only be changed on a device with access",
        "{uid}: Termine dieses Kalenders lassen sich nur auf einem Gerät mit Zugang ändern",
    ),
    (
        "sync.tooManyEdits",
        "{uid}: too many concurrent changes, the next sync tries again",
        "{uid}: zu viele gleichzeitige Änderungen, der nächste Sync versucht es erneut",
    ),
    (
        "sync.nativeDeclined",
        "The invitation “{title}” was declined meanwhile, so your change to it is gone too",
        "Die Einladung „{title}“ wurde inzwischen abgelehnt, damit entfällt auch deine Änderung daran",
    ),
    (
        "sync.nativeGone",
        "“{title}” no longer reaches this device, so your change to it is gone too",
        "„{title}“ kommt auf diesem Gerät nicht mehr an, damit entfällt auch deine Änderung daran",
    ),
    (
        "sync.nativeDeleted",
        "“{title}” was deleted in its calendar meanwhile, so your change to it is gone too",
        "„{title}“ wurde inzwischen im zugehörigen Kalender gelöscht, damit entfällt auch deine Änderung daran",
    ),
    (
        "sync.googleCreateOnly",
        "Google events can only be created in Google",
        "Google-Termine können nur in Google angelegt werden",
    ),
    (
        "sync.googleKind",
        "a Google event cannot become something else",
        "ein Google-Termin kann nicht zu etwas anderem werden",
    ),
    (
        "sync.googleReadOnly",
        "{uid}: you may not change this Google event (only the organizer can)",
        "{uid}: Diesen Google-Termin darfst du nicht ändern (nur der Organisator)",
    ),
    ("field.fixed", "Time fixed", "Zeit fixiert"),
    ("field.conference", "Video call", "Videokonferenz"),
    (
        "sync.googleAccount",
        "Google events cannot be moved between accounts",
        "Google-Termine können nicht zwischen Accounts verschoben werden",
    ),
    ("sync.entry", "{cal}, entry {id} ({kind}, {len} characters)", "{cal}, Eintrag {id} ({kind}, {len} Zeichen)"),
    (
        "sync.refused",
        "{account}: the provider refuses access to this calendar, so it was left out ({error}). The next sync tries again.",
        "{account}: Der Anbieter verweigert den Zugriff auf diesen Kalender, er wurde ausgelassen ({error}). Der nächste Sync versucht es wieder.",
    ),
    (
        "device.calendarRefuses",
        "Google or Outlook refuses access to it, or it no longer exists there",
        "Google oder Outlook verweigert den Zugriff darauf, oder es gibt ihn dort nicht mehr",
    ),
    ("sync.dataCalendar", "Kaboome data calendar", "Kaboome-Datenkalender"),
    ("sync.recordId", "Record {id} does not match its ID", "Datensatz {id} passt nicht zu seiner ID"),
    ("sync.unknownCalendar", "unknown calendar {cal}", "unbekannter Kalender {cal}"),
    // Crypto and keys
    (
        "crypto.decrypt",
        "Decryption failed (wrong key or tampered data)",
        "Entschlüsselung fehlgeschlagen (falscher Schlüssel oder manipulierte Daten)",
    ),
    ("crypto.unknownKey", "unknown key ID {id}", "unbekannte Schlüssel-ID {id}"),
    ("crypto.malformed", "invalid format: {what}", "ungültiges Format: {what}"),
    ("crypto.provider", "Crypto module error: {what}", "Kryptomodul-Fehler: {what}"),
    (
        "sync.noGroupKey",
        "this device has no key for group {account} yet",
        "Dieses Gerät hat noch keinen Schlüssel für die Gruppe {account}",
    ),
    (
        "sync.groupOffline",
        "{account} is not signed in on this device",
        "{account} ist auf diesem Gerät nicht angemeldet",
    ),
    ("vault.unknownAccount", "unknown calendar {id}", "unbekannter Kalender {id}"),
    (
        "device.contactsFailed",
        "Could not fetch the address book of {account}: {error}",
        "Adressbuch von {account} nicht abrufbar: {error}",
    ),
    ("device.alreadyGroup", "this calendar is a group already", "Dieser Kalender ist schon eine Gruppe"),
    (
        "device.groupNotPrivate",
        "the private calendar cannot be a group; add the shared calendar as a calendar of its own",
        "Der private Kalender kann keine Gruppe sein; füge den geteilten Kalender als eigenen Kalender hinzu",
    ),
    (
        "device.groupGoogleOnly",
        "groups need a Google calendar (Outlook does not list Kaboome's records there)",
        "Gruppen brauchen einen Google-Kalender (Outlook liefert Kaboomes Einträge dort nicht aus)",
    ),
    ("device.notGroup", "this calendar is not a group", "Dieser Kalender ist keine Gruppe"),
    ("device.chooseCalendarFirst", "choose the shared calendar first", "Wähle zuerst den geteilten Kalender"),
    (
        "device.sharedCalendarMissing",
        "the shared calendar {calendar} is not in this login's calendar list; ask for it to be shared with you first",
        "Der geteilte Kalender {calendar} fehlt in der Kalenderliste dieser Anmeldung; lass ihn erst mit dir teilen",
    ),
    (
        "device.inviteMissing",
        "no invitation found: it expired or was used; ask for a new one",
        "Keine Einladung gefunden: abgelaufen oder schon benutzt; lass dir eine neue zeigen",
    ),
    (
        "device.otherKey",
        "this recovery code belongs to another Kaboome",
        "Dieser Wiederherstellungscode gehört zu einem anderen Kaboome",
    ),
    ("group.code", "This is not a group invitation (KBG1:…)", "Das ist keine Gruppen-Einladung (KBG1:…)"),
    (
        "group.expired",
        "The invitation has expired; ask for a new one",
        "Die Einladung ist abgelaufen; lass dir eine neue zeigen",
    ),
    ("crypto.codeLength", "Recovery code has the wrong length", "Recovery-Code hat die falsche Länge"),
    (
        "crypto.codeChecksum",
        "Recovery code: checksum does not match (typo?)",
        "Recovery-Code: Prüfsumme stimmt nicht (Tippfehler?)",
    ),
    ("crypto.payloadTooLarge", "payload too large", "Payload zu groß"),
    ("crypto.notEnvelope", "not a Kaboome envelope", "kein Kaboome-Envelope"),
    ("crypto.recoveryCode", "recovery code", "Recovery-Code"),
    ("crypto.keyIdMissing", "key ID missing", "Schlüssel-ID fehlt"),
    ("crypto.base64", "Base64", "Base64"),
    ("crypto.tooShort", "too short", "zu kurz"),
    ("crypto.otherId", "belongs to another entry", "gehört zu einem anderen Eintrag"),
    ("crypto.padding", "padding", "Padding"),
    ("crypto.inflate", "compressed content", "komprimierter Inhalt"),
    (
        "sync.recordTooLarge",
        "{what} is too large to sync ({len} characters encrypted)",
        "{what} ist zu groß zum Synchronisieren ({len} Zeichen verschlüsselt)",
    ),
    (
        "sync.damaged",
        "{entry} cannot be read ({error}); this device's version is sent again",
        "{entry} ist nicht lesbar ({error}); die Version dieses Geräts wird neu gesendet",
    ),
    (
        "sync.hiddenInGroup",
        "“{title}” is encrypted in the group's calendar again, because its entry there was damaged; you can show it again in the event",
        "„{title}“ ist im Kalender der Gruppe wieder verschlüsselt, weil der Eintrag dort beschädigt war; im Termin lässt sich das wieder ändern",
    ),
    (
        "sync.backInGroup",
        "“{title}” was deleted on another device and is back because of your change, encrypted in the group's calendar; you can show it again in the event",
        "„{title}“ wurde auf einem anderen Gerät gelöscht und ist wegen deiner Änderung wieder da, im Kalender der Gruppe verschlüsselt; im Termin lässt sich das wieder ändern",
    ),
    (
        "sync.damagedUnknown",
        "{entry} cannot be read ({error}) and is skipped",
        "{entry} ist nicht lesbar ({error}) und wird übersprungen",
    ),
    (
        "sync.damagedKept",
        "{entry} cannot be read ({error}) and may have held a newer edit, so what you deleted is back; delete it again if it should go",
        "{entry} ist nicht lesbar ({error}) und enthielt vielleicht eine neuere Änderung; das Gelöschte ist deshalb wieder da und lässt sich erneut löschen",
    ),
    (
        "sync.deletionWaits",
        "its record in the calendar was damaged and may have held a newer edit, so it is back; delete it again if it should go",
        "der Datensatz im Kalender war beschädigt und enthielt vielleicht eine neuere Änderung; der Eintrag ist deshalb wieder da und lässt sich erneut löschen",
    ),
    (
        "sync.waits",
        "{entry} cannot be read on this device; the change made here waits until it can",
        "{entry} ist auf diesem Gerät nicht lesbar; die Änderung von hier wartet, bis das möglich ist",
    ),
    (
        "sync.newer",
        "{entry} was written by a newer version of Kaboome and is skipped. Update Kaboome on this device",
        "{entry} stammt von einer neueren Kaboome-Version und wird übersprungen. Aktualisiere Kaboome auf diesem Gerät",
    ),
    (
        "undo.late",
        "Too late to undo: the change may have been sent already",
        "Zu spät zum Rückgängigmachen: Die Änderung wurde vielleicht schon gesendet",
    ),
    (
        "undo.changed",
        "“{what}” was changed since then, so this cannot be undone",
        "„{what}“ wurde seitdem geändert, deshalb lässt sich das nicht rückgängig machen",
    ),
    (
        "undo.gone",
        "“{what}” was deleted meanwhile, so this cannot be undone",
        "„{what}“ wurde inzwischen gelöscht, deshalb lässt sich das nicht rückgängig machen",
    ),
    ("keys.notFound", "Key not found ({path}): {error}", "Schlüssel nicht gefunden ({path}): {error}"),
    // Calendar API
    ("api.notFound", "404 not found", "404 nicht gefunden"),
    ("api.conflict", "409 ID already exists", "409 ID existiert bereits"),
    ("api.stale", "412 outdated etag", "412 veraltetes etag"),
    ("api.gone", "410 sync token expired", "410 Sync-Token abgelaufen"),
    ("api.badEventId", "400 invalid event ID {id}", "400 ungültige Event-ID {id}"),
    (
        "api.declineUnsupported",
        "this calendar cannot decline invitations",
        "Dieser Kalender kann keine Einladungen ablehnen",
    ),
    ("api.notInvited", "you are not a guest of this event", "Du bist kein Gast dieses Termins"),
    // Google connection (kaboome-google)
    ("google.badResponse", "unreadable answer from the calendar provider", "unlesbare Antwort vom Kalenderanbieter"),
    ("google.notSignedIn", "{account} is not signed in", "{account} ist nicht angemeldet"),
    ("google.noCalendarId", "no calendar ID", "keine Kalender-ID"),
    ("google.calendarWithoutId", "calendar without ID", "Kalender ohne ID"),
    ("google.eventWithoutId", "event without ID", "Event ohne ID"),
    ("google.noSyncToken", "no nextSyncToken", "kein nextSyncToken"),
    ("google.network", "Network: {error}", "Netzwerk: {error}"),
    ("google.error", "Google {status} {reason}: {message}", "Google {status} {reason}: {message}"),
    ("google.noMessage", "no message", "ohne Meldung"),
    (
        "google.keepsFailing",
        "Google keeps answering with errors, try again later",
        "Google antwortet dauerhaft mit Fehlern, später erneut versuchen",
    ),
    ("oauth.clientFile", "Client file {path}: {error}", "Client-Datei {path}: {error}"),
    (
        "oauth.clientJson",
        "Client file is not valid Google client JSON",
        "Client-Datei ist kein gültiges Google-Client-JSON",
    ),
    (
        "oauth.clientType",
        "Client file: no client of type “Desktop app”",
        "Client-Datei: kein Client vom Typ „Desktop-App“",
    ),
    ("oauth.clientUri", "Client file: unexpected auth address", "Client-Datei: unerwartete Auth-Adresse"),
    // The page in the browser after the sign-in (oauth_page.rs).
    ("oauth.pageReturnTitle", "Almost done", "Fast fertig"),
    (
        "oauth.pageReturn",
        "Please go back to the Kaboome app to finish signing in.",
        "Bitte wechsle zurück zur Kaboome-App, um die Anmeldung abzuschließen.",
    ),
    ("oauth.pageFailedTitle", "Sign-in failed", "Anmeldung fehlgeschlagen"),
    (
        "oauth.pageFailed",
        "Go back to Kaboome and try signing in again.",
        "Wechsle zurück zu Kaboome und versuche die Anmeldung erneut.",
    ),
    ("oauth.pageDoneTitle", "Signed in", "Angemeldet"),
    ("oauth.loopback", "Loopback port: {error}", "Loopback-Port: {error}"),
    ("oauth.openBrowser", "Please open this address in the browser:", "Bitte diese Adresse im Browser öffnen:"),
    (
        "oauth.missingScopes",
        "not all permissions were granted, missing: {scopes}. Please sign in again and tick all boxes.",
        "nicht alle Berechtigungen erteilt, es fehlt: {scopes}. Bitte erneut anmelden und alle Häkchen setzen.",
    ),
    ("oauth.noRefreshToken", "Google did not return a refresh token", "Google hat keinen Refresh-Token geliefert"),
    ("oauth.request", "Token request: {error}", "Token-Anfrage: {error}"),
    (
        "oauth.expired",
        "Sign-in expired or revoked: please sign in again",
        "Anmeldung abgelaufen oder widerrufen: bitte erneut anmelden",
    ),
    ("oauth.rejected", "Token request rejected ({status} {code})", "Token-Anfrage abgelehnt ({status} {code})"),
    ("oauth.unexpected", "unexpected token response", "unerwartete Token-Antwort"),
    ("oauth.timeout", "no sign-in within 5 minutes", "keine Anmeldung innerhalb von 5 Minuten"),
    ("oauth.wrongState", "sign-in with a wrong state value rejected", "Anmeldung mit falschem state-Wert verworfen"),
    ("oauth.cancelled", "Sign-in cancelled: {error}", "Anmeldung abgebrochen: {error}"),
    (
        "oauth.pageDone",
        "You can close this window and return to Kaboome.",
        "Du kannst dieses Fenster schließen und zu Kaboome zurückkehren.",
    ),
    ("device.noGoogle", "no Google configured", "kein Google konfiguriert"),
    ("device.noMock", "no mock configured ({cfg})", "kein Mock konfiguriert ({cfg})"),
    ("device.mockNoLogin", "The mock Google needs no sign-in", "Mock-Google braucht keine Anmeldung"),
    ("device.unknownConfig", "unknown Google configuration {cfg}", "unbekannte Google-Konfiguration {cfg}"),
    (
        "device.pairingBroken",
        "This QR code is damaged or incomplete. Show it again on the other device, or enter the recovery code.",
        "Dieser QR-Code ist beschädigt oder unvollständig. Zeige ihn auf dem anderen Gerät noch einmal an oder gib den Recovery-Code ein.",
    ),
    (
        "device.pairingNewer",
        "This QR code comes from a newer version of Kaboome. Update Kaboome on this device, or enter the recovery code.",
        "Dieser QR-Code stammt von einer neueren Version von Kaboome. Aktualisiere Kaboome auf diesem Gerät oder gib den Recovery-Code ein.",
    ),
    (
        "device.noClient",
        "No Google client found. Put the client_secret_….json of your Google Cloud project into one of these folders: {dirs} (guide: docs/GOOGLE_SETUP.md; CLI: kb google setup <client-file>)",
        "Kein Google-Client gefunden. Lege die client_secret_….json deines Google-Cloud-Projekts in einen dieser Ordner: {dirs} (Anleitung: docs/GOOGLE_SETUP.md; CLI: kb google setup <client-datei>)",
    ),
    (
        "device.privatNotSignedIn",
        "Your personal calendar is not connected yet. Kaboome keeps its data there, so it can only sync after you sign in.",
        "Dein privater Kalender ist noch nicht verbunden. Kaboome speichert dort seine Daten und kann erst nach der Anmeldung synchronisieren.",
    ),
    (
        "device.noDataCalendar",
        "Kaboome's calendar in your personal account is missing. Sign in to the personal calendar again to recreate it.",
        "Der Kaboome-Kalender in deinem privaten Konto fehlt. Melde den privaten Kalender erneut an, um ihn wieder anzulegen.",
    ),
    (
        "device.noOutlookClient",
        "No Microsoft app registration found. Put an outlook_client.json ({\"client_id\": \"…\"}) into one of these folders: {dirs} (guide: docs/OUTLOOK_SETUP.md; CLI: KABOOME_OUTLOOK_CLIENT=<client id or file>)",
        "Keine Microsoft-App-Registrierung gefunden. Lege eine outlook_client.json ({\"client_id\": \"…\"}) in einen dieser Ordner: {dirs} (Anleitung: docs/OUTLOOK_SETUP.md; CLI: KABOOME_OUTLOOK_CLIENT=<Client-ID oder Datei>)",
    ),
    (
        "device.pendingReview",
        "There are unreviewed changes in the folder. Approve or discard them first.",
        "Es gibt ungeprüfte Änderungen im Ordner. Erst freigeben oder verwerfen.",
    ),
    (
        "device.calendarTaken",
        "This calendar is already connected as {account}",
        "Dieser Kalender ist schon als {account} verbunden",
    ),
    // Desktop inboxes and invitation review
    ("invite.size", "Invitation too large", "Die Einladung ist zu groß."),
    ("invite.meeting", "Invalid meeting", "Ungültige Besprechung"),
    ("invite.components", "Too many components", "Zu viele Kalenderkomponenten"),
    ("invite.event", "Missing VEVENT", "Der Kalendereintrag (VEVENT) fehlt."),
    (
        "invite.series",
        "Series exceptions require calendar sync",
        "Für Serienausnahmen ist ein Kalenderabgleich erforderlich.",
    ),
    ("invite.stamp", "Invalid DTSTAMP", "Ungültiger Zeitstempel (DTSTAMP)"),
    ("invite.start", "Invalid start", "Ungültiger Beginn"),
    ("invite.duration", "Invalid duration", "Ungültige Dauer"),
    ("invite.invalid", "Invalid invitation", "Ungültige Einladung"),
    ("invite.pending", "Review the pending invitation first", "Prüfe zuerst die ausstehende Einladung."),
    ("invite.sequence", "Invalid invitation sequence number", "Ungültige Versionsnummer der Einladung"),
    ("invite.senders", "{n} senders: {list}", "{n} Absender: {list}"),
    ("invite.senderUnclear", "Sender unclear", "Absender unklar"),
    ("invite.mime", "Could not read the email.", "Die E-Mail konnte nicht gelesen werden."),
    ("mail.operation", "Could not complete the request for {source}. Check your connection, mailbox permissions and message size (2 MiB maximum).", "Anfrage für {source} fehlgeschlagen. Prüfe Verbindung, Postfachrechte und Nachrichtengröße (maximal 2 MiB)."),
    ("mail.address", "Check the email address.", "Prüfe die E-Mail-Adresse."),
    ("mail.draft", "Check the subject and message.", "Prüfe Betreff und Nachricht."),
    ("mail.smtp", "Check SMTP settings and sign-in.", "Prüfe SMTP-Einstellungen und Anmeldung."),
    ("mail.rejected", "Message not sent. Check the recipient and account settings.", "Nicht gesendet. Prüfe Empfänger und Kontoeinstellungen."),
    ("mail.sendFailed", "Delivery unconfirmed. Check Sent before trying again.", "Versand unbestätigt. Prüfe vor einem erneuten Versuch den Gesendet-Ordner."),
    ("mail.reminder", "Email reminder", "E-Mail-Erinnerung"),
    ("mail.consent", "Enable the mail client for this mailbox first.", "Aktiviere zuerst den Mailclient für dieses Postfach."),
    ("mail.folder", "This folder is unavailable.", "Dieser Ordner ist nicht verfügbar."),
    ("mail.stale", "Refresh the folder. The message may be unavailable or larger than 2 MiB.", "Aktualisiere den Ordner. Die Nachricht fehlt möglicherweise oder ist größer als 2 MiB."),
    ("mail.settings", "Check your IMAP settings.", "Prüfe die IMAP-Einstellungen."),
    ("mail.connect", "IMAP connection or sign-in failed.", "IMAP-Verbindung oder Anmeldung fehlgeschlagen."),
    ("mail.inbox", "Could not read the IMAP inbox.", "Der IMAP-Posteingang konnte nicht gelesen werden."),
    (
        "mail.skipped",
        "{source} skipped {count} unsupported messages.",
        "{source} hat {count} nicht unterstützte Nachrichten übersprungen.",
    ),
    ("mail.failed", "Could not check the {source} inbox.", "Der Posteingang von {source} konnte nicht geprüft werden."),
    (
        "mail.login",
        "Sign in to {source} again to read invitations.",
        "Melde dich erneut bei {source} an, um Einladungen zu lesen.",
    ),
    (
        "mail.pending",
        "Review the pending invitation before importing more messages from {source}.",
        "Prüfe die ausstehende Einladung, bevor du weitere Nachrichten aus {source} importierst.",
    ),
    // App commands
    ("app.badAnswer", "Unknown answer", "Unbekannte Antwort"),
    ("app.notInvited", "You are not invited to this event", "Du bist zu diesem Termin nicht eingeladen"),
    (
        "app.syncGroupFirst",
        "Sync once before inviting people in a group",
        "Vor dem Einladen in einer Gruppe einmal synchronisieren",
    ),
    (
        "app.notGroupMember",
        "{address} is not a member of {group} (or has not synced since joining)",
        "{address} ist kein Mitglied von {group} (oder hat seit dem Beitritt nicht synchronisiert)",
    ),
    (
        "app.groupInviteEncrypted",
        "In a group, guests are invited encrypted; choose “Nobody notified”",
        "In einer Gruppe werden Gäste verschlüsselt eingeladen; bitte „Niemand benachrichtigt“ wählen",
    ),
    ("app.badAddress", "Not an e-mail address: {address}", "Keine E-Mail-Adresse: {address}"),
    ("app.syncAlreadyRunning", "Sync is already running", "Sync läuft bereits"),
    ("app.internal", "internal error, please restart the app", "interner Fehler, bitte App neu starten"),
    ("app.noFolder", "No Kaboome folder open", "Kein Kaboome-Ordner geöffnet"),
    ("app.alreadySetUp", "Kaboome is already set up", "Kaboome ist schon eingerichtet"),
    ("app.unknownAccount", "unknown calendar", "unbekannter Kalender"),
    ("app.unknownProvider", "unknown provider (google or outlook)", "unbekannter Anbieter (google oder outlook)"),
    ("app.titleMissing", "Title is missing", "Titel fehlt"),
    ("app.checkDuration", "The effort must be more than zero", "Der Aufwand muss größer als null sein"),
    ("app.goalWeek", "{done} of {target} this week", "{done} von {target} diese Woche"),
    ("app.focus", "Focus", "Fokus"),
    ("app.rulePause", "pauses “{task}”", "pausiert „{task}“"),
    ("app.ruleEffort", "“{task}” takes {mins} min", "„{task}“ dauert {mins} min"),
    ("app.ruleNoFocus", "no focus time", "keine Fokuszeit"),
    ("app.ruleFocusMax", "at most {mins} min focus time a day", "höchstens {mins} min Fokuszeit am Tag"),
    ("app.ruleFocusHours", "focus time only {days} {from}–{to}", "Fokuszeit nur {days} {from}–{to}"),
    ("app.focusHours", "Working hours", "Arbeitszeiten"),
    (
        "app.badHours",
        "Choose at least one day, and an end after the start",
        "Wähle mindestens einen Tag und ein Ende nach dem Beginn",
    ),
    ("app.badRule", "unknown rule {rule}", "unbekannte Regel {rule}"),
    (
        "app.stateRepeatEnd",
        "A repeating state needs an end for its first time",
        "Ein wiederholter Zustand braucht ein Ende für das erste Mal",
    ),
    (
        "meeting.badGuests",
        "Name at least one guest who is needed, each with an e-mail address and only once",
        "Nenne mindestens einen Gast, der dabei sein muss, jeden mit E-Mail-Adresse und nur einmal",
    ),
    (
        "meeting.badLength",
        "The meeting takes 5 minutes to 12 hours, every 1, 2 or 4 weeks",
        "Das Treffen dauert 5 Minuten bis 12 Stunden, alle 1, 2 oder 4 Wochen",
    ),
    (
        "meeting.badHours",
        "On at least one day the allowed time has to be long enough for the meeting",
        "An mindestens einem Tag muss die erlaubte Zeit für das Treffen reichen",
    ),
    ("meeting.badZone", "Unknown time zone: {zone}", "Unbekannte Zeitzone: {zone}"),
    (
        "meeting.noGroup",
        "Invitations are not sent from a group's calendar: choose another one",
        "Aus dem Kalender einer Gruppe werden keine Einladungen verschickt: wähle einen anderen",
    ),
    (
        "meeting.notReached",
        "This device is not signed in to that calendar. Confirm the meeting on a device that is",
        "Dieses Gerät ist für diesen Kalender nicht angemeldet. Bestätige das Treffen auf einem, das es ist",
    ),
    ("meeting.gone", "This meeting was ended on another device", "Dieses Treffen wurde auf einem anderen Gerät beendet"),
    ("app.freeWindowTitle", "Free time has begun", "Freie Zeit hat begonnen"),
    (
        "app.overrunBody",
        "The {mins} min you estimated are up – done, or do you need more time?",
        "Deine geschätzten {mins} min sind um – fertig, oder brauchst du noch etwas?",
    ),
    (
        "app.freeWindowBody",
        "Choose a task and start it – or enter free time if you want a break.",
        "Wähle eine Aufgabe und starte sie – oder trag freie Zeit ein, wenn du Pause willst.",
    ),
    ("app.earliestBeforeDue", "“Not before” must be before the deadline", "„Frühestens“ muss vor der Deadline liegen"),
    ("app.eventNotFound", "Event not found", "Termin nicht gefunden"),
    ("app.endAfterStart", "The end must be after the start", "Das Ende muss nach dem Beginn liegen"),
    (
        "app.editInGoogle",
        "Only the organizer can change this event (in Google)",
        "Diesen Termin kann nur der Organisator ändern (in Google)",
    ),
    ("app.badLink", "Only https links can be opened", "Nur https-Links lassen sich öffnen"),
    (
        "app.moveInGoogle",
        "Only the organizer can move this event (in Google)",
        "Diesen Termin kann nur der Organisator verschieben (in Google)",
    ),
    (
        "app.deleteOnOtherDevice",
        "This calendar is not signed in on this device; remove the event on a device that is",
        "Dieser Kalender ist auf diesem Gerät nicht angemeldet; entferne den Termin auf einem Gerät mit Zugang",
    ),
    ("app.notEvent", "not an event", "kein Termin"),
    ("app.unknownRepeat", "unknown repetition", "unbekannte Wiederholung"),
    ("app.unknownCalendar", "unknown calendar", "unbekannter Kalender"),
    (
        "app.recurringInDialog",
        "Please change recurring events in the dialog",
        "Wiederkehrende Termine bitte im Dialog ändern",
    ),
    ("app.entryNotFound", "Entry not found", "Eintrag nicht gefunden"),
    ("app.desktopOnly", "Only available on the desktop", "Nur auf dem Desktop verfügbar"),
    ("app.noVsCode", "VS Code not found", "VS Code nicht gefunden"),
    // Updates
    (
        "update.failed",
        "GitHub could not be asked for updates: {error}",
        "GitHub ließ sich nicht nach Updates fragen: {error}",
    ),
    (
        "update.limited",
        "GitHub allows no more requests from this network right now. Please try again later.",
        "GitHub erlaubt aus diesem Netz gerade keine weiteren Anfragen. Bitte später noch einmal versuchen.",
    ),
    ("update.gone", "This update is no longer offered", "Dieses Update wird nicht mehr angeboten"),
    ("update.running", "The update is already being downloaded", "Das Update wird bereits heruntergeladen"),
    ("update.download", "The download failed: {error}", "Der Download ist fehlgeschlagen: {error}"),
    (
        "update.checksum",
        "The downloaded file does not match the release's checksum and was deleted. Please try again.",
        "Die heruntergeladene Datei passt nicht zur Prüfsumme der Version und wurde gelöscht. Bitte noch einmal versuchen.",
    ),
    (
        "update.signature",
        "The update is not signed with the same key as the installed app. Kaboome does not install it.",
        "Das Update ist nicht mit demselben Schlüssel signiert wie die installierte App. Kaboome installiert es nicht.",
    ),
    (
        "update.wrongApp",
        "The downloaded file is not a newer version of this app. Kaboome does not install it.",
        "Die heruntergeladene Datei ist keine neuere Version dieser App. Kaboome installiert sie nicht.",
    ),
    ("update.storage", "Not enough storage for the update", "Zu wenig Speicherplatz für das Update"),
    (
        "update.install",
        "Android could not install the update: {error}",
        "Android konnte das Update nicht installieren: {error}",
    ),
    // Assistant
    (
        "agent.ollamaUnreachable",
        "Ollama is not running on this computer ({address}: {error}). Start the Ollama app, or install it from https://ollama.com/download, then try again.",
        "Ollama läuft nicht auf diesem Computer ({address}: {error}). Starte die Ollama-App oder installiere sie von https://ollama.com/download und versuche es dann erneut.",
    ),
    (
        "agent.modelMissing",
        "The selected model is not installed in Ollama ({error}). Choose another model above, or download it in the Ollama app.",
        "Das gewählte Modell ist in Ollama nicht installiert ({error}). Wähle oben ein anderes Modell oder lade es in der Ollama-App herunter.",
    ),
    (
        "agent.cloudModel",
        "“{model}” does not run on this computer but in Ollama's cloud. Your chat and what is in your calendar would go to ollama.com, so Kaboome does not use such models. Nothing was sent. Choose another model above.",
        "„{model}“ läuft nicht auf diesem Computer, sondern in der Cloud von Ollama. Dein Chat und Inhalte deines Kalenders gingen an ollama.com, deshalb verwendet Kaboome solche Modelle nicht. Es wurde nichts gesendet. Wähle oben ein anderes Modell.",
    ),
    (
        "agent.deviceSpace",
        "There is not enough free space for the model (3 GB).",
        "Für das Modell ist nicht genug Speicher frei (3 GB).",
    ),
    (
        "agent.deviceAbsent",
        "The model is not on this phone yet.",
        "Das Modell ist noch nicht auf diesem Handy.",
    ),
    (
        "agent.deviceMemory",
        "There is not enough free memory for the model. Close other apps and try again.",
        "Für das Modell ist nicht genug Arbeitsspeicher frei. Schließe andere Apps und versuche es erneut.",
    ),
    ("agent.deviceStopped", "Stopped.", "Angehalten."),
    (
        "agent.deviceFailed",
        "The model could not answer. Please try again, or start a new conversation.",
        "Das Modell konnte nicht antworten. Bitte versuche es erneut oder beginne eine neue Unterhaltung.",
    ),
    (
        "app.mcpConsent",
        "Allowing other AI programs needs your confirmation",
        "Andere KI-Programme zuzulassen braucht deine Bestätigung",
    ),
    (
        "agent.claudeConsent",
        "Claude is only used after you have agreed to what is sent to Anthropic.",
        "Claude wird erst verwendet, wenn du zugestimmt hast, was an Anthropic gesendet wird.",
    ),
    (
        "agent.claudeMissing",
        "Claude Code was not found on this computer.",
        "Claude Code wurde auf diesem Computer nicht gefunden.",
    ),
    (
        "agent.claudeStart",
        "Claude Code could not be started ({error}).",
        "Claude Code ließ sich nicht starten ({error}).",
    ),
    (
        "agent.claudeOutdated",
        "Claude Code is too old for Kaboome: {path} is version {version}, and Kaboome needs {required} or newer. Update it with “claude update”, then try again.",
        "Claude Code ist zu alt für Kaboome: {path} hat Version {version}, Kaboome braucht {required} oder neuer. Aktualisiere es mit „claude update“ und versuche es dann erneut.",
    ),
    (
        "agent.claudeUnknown",
        "{path} does not say which version of Claude Code it is. Kaboome needs {required} or newer and did not start it. Update it with “claude update”, then try again.",
        "{path} sagt nicht, welche Version von Claude Code es ist. Kaboome braucht {required} oder neuer und hat es nicht gestartet. Aktualisiere es mit „claude update“ und versuche es dann erneut.",
    ),
    (
        "agent.claudeOption",
        "Claude Code did not accept the option {option}. Kaboome used {path}, version {version}, and needs {required} or newer. If updating Claude Code does not help, please report this.",
        "Claude Code hat die Option {option} nicht angenommen. Kaboome hat {path} in Version {version} verwendet und braucht {required} oder neuer. Hilft eine Aktualisierung von Claude Code nicht, melde das bitte.",
    ),
    (
        "agent.claudeEnded",
        "Claude Code ended without an answer. Please try again.",
        "Claude Code hat sich ohne Antwort beendet. Bitte versuche es erneut.",
    ),
    (
        "agent.claudeTimeout",
        "Claude did not answer within 10 minutes and was stopped.",
        "Claude hat 10 Minuten lang nicht geantwortet und wurde beendet.",
    ),
    (
        "agent.claudeTools",
        "Claude Code offered tools that are not Kaboome's. For your safety nothing was run.",
        "Claude Code hat Werkzeuge angeboten, die nicht von Kaboome sind. Zu deiner Sicherheit wurde nichts ausgeführt.",
    ),
    (
        "agent.claudeFailed",
        "Claude: {error}",
        "Claude: {error}",
    ),
    (
        "agent.claudeLogin",
        "The sign-in to Claude could not be started. Please try again.",
        "Die Anmeldung bei Claude ließ sich nicht starten. Bitte versuche es erneut.",
    ),
    (
        "agent.claudeCode",
        "The sign-in did not work. The code may be incomplete or expired; please sign in again.",
        "Die Anmeldung hat nicht geklappt. Der Code ist vielleicht unvollständig oder abgelaufen; bitte melde dich erneut an.",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(s: &str) -> Vec<&str> {
        let mut v: Vec<&str> = s.split('{').skip(1).filter_map(|p| p.split_once('}').map(|(n, _)| n)).collect();
        v.sort();
        v
    }

    #[test]
    fn every_message_has_both_languages_with_the_same_placeholders() {
        let mut keys = std::collections::BTreeSet::new();
        for (key, en, de) in MESSAGES {
            assert!(keys.insert(key), "duplicate key {key}");
            assert!(!en.is_empty() && !de.is_empty(), "{key}");
            assert_eq!(placeholders(en), placeholders(de), "{key}");
        }
    }

    /// Every `t!("…")` in this workspace names a message that exists.
    #[test]
    fn every_used_key_exists() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let mut missing = Vec::new();
        let mut stack = vec![
            std::path::PathBuf::from(root).join("crates"),
            std::path::PathBuf::from(root).join("apps/desktop/src-tauri/src"),
        ];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = entry.path();
                if p.is_dir() && !p.ends_with("target") {
                    stack.push(p);
                } else if p.extension().is_some_and(|e| e == "rs") && !p.ends_with("kaboome-core/src/i18n.rs") {
                    let text = std::fs::read_to_string(&p).unwrap();
                    // `t!("` not preceded by a letter (that would be `format!(` etc.).
                    for (i, _) in text.match_indices("t!(\"") {
                        if text[..i].chars().last().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                            continue;
                        }
                        let key = text[i + 4..].split('"').next().unwrap();
                        if !MESSAGES.iter().any(|(k, ..)| *k == key) {
                            missing.push(format!("{}: {key}", p.display()));
                        }
                    }
                }
            }
        }
        assert!(missing.is_empty(), "missing messages: {missing:#?}");
    }

    #[test]
    fn placeholders_are_filled_in() {
        assert_eq!(tr("vault.exists", &[("path", "/x".into())]), "/x already exists");
    }
}
