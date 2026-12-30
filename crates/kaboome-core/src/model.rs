//! Domain model and its mapping to/from iCalendar components.

use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};

use crate::checklist::Tick;
use crate::ics::{self, Component, Prop};

/// A Kaboome calendar ("account"): a short, stable ASCII id (`[a-z0-9-]`, at most
/// 24 characters) used in folder names (`calendars/<id>/`), native UIDs and the
/// sync bookkeeping. Exactly one, `private`, is mandatory: it holds the data
/// calendar. Name and provider live in the account list (`accounts.rs`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Account {
    bytes: [u8; Account::MAX_LEN],
    len: u8,
}

impl Account {
    pub const MAX_LEN: usize = 24;
    /// The mandatory private calendar, home of the data calendar.
    pub const PRIVATE: Account = Account::from_static("private");
    /// What the second calendar of older versions (`beruflich`) became.
    pub const WORK: Account = Account::from_static("work");

    const fn from_static(s: &str) -> Account {
        let b = s.as_bytes();
        let mut bytes = [0u8; Account::MAX_LEN];
        let mut i = 0;
        while i < b.len() {
            bytes[i] = b[i];
            i += 1;
        }
        Account { bytes, len: b.len() as u8 }
    }

    /// A valid id as is (no legacy names).
    pub fn new(s: &str) -> Option<Self> {
        let ok = !s.is_empty()
            && s.len() <= Account::MAX_LEN
            && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            && !s.starts_with('-')
            && !s.ends_with('-');
        ok.then(|| Account::from_static(s))
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..self.len as usize]).expect("ASCII")
    }

    /// An id from a file, folder or record. Also understands the names of older
    /// versions (`privat`, `beruflich`), case-insensitively.
    pub fn parse(s: &str) -> Option<Self> {
        let lower = s.to_ascii_lowercase();
        match lower.as_str() {
            "privat" => Some(Account::PRIVATE),
            "beruflich" => Some(Account::WORK),
            other => Account::new(other),
        }
    }

    /// The id of an older version's name, if `s` is one (`privat` → `private`).
    pub fn legacy(s: &str) -> Option<Self> {
        match s {
            "privat" => Some(Account::PRIVATE),
            "beruflich" => Some(Account::WORK),
            _ => None,
        }
    }

    pub fn is_private(&self) -> bool {
        *self == Account::PRIVATE
    }

    /// A free id derived from a display name (`"ACME GmbH"` → `acme-gmbh`), not in `taken`.
    pub fn slug(name: &str, taken: &[Account]) -> Account {
        let mut base = String::new();
        for c in name.chars().flat_map(char::to_lowercase) {
            let c = match c {
                'ä' => 'a',
                'ö' => 'o',
                'ü' => 'u',
                'ß' => 's',
                c => c,
            };
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                base.push(c);
            } else if !base.ends_with('-') && !base.is_empty() {
                base.push('-');
            }
        }
        base.truncate(Account::MAX_LEN - 3);
        let base = base.trim_end_matches('-');
        let base = if base.is_empty() || base == "privat" || base == "beruflich" { "calendar" } else { base };
        (1..)
            .map(|n| if n == 1 { base.to_owned() } else { format!("{base}-{n}") })
            .filter_map(|s| Account::new(&s))
            .find(|a| !taken.contains(a))
            .expect("infinitely many candidates")
    }
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Account({})", self.as_str())
    }
}

impl std::fmt::Display for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl serde::Serialize for Account {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> serde::Deserialize<'de> for Account {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Account::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("invalid account id {s:?}")))
    }
}

/// Free/busy, mapped to `TRANSP` (OPAQUE = busy, TRANSPARENT = free).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transp {
    Busy,
    Free,
}

/// How an event shows in one of the user's other calendars (`Event::also`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Visibility {
    /// Only as busy time (a merged "Blocked" entry): what every other calendar
    /// gets anyway; listing it makes the choice explicit.
    Busy,
    /// A plaintext copy with title, location and notes. The provider of that
    /// calendar reads them, so this is only set after an explicit confirmation.
    Details,
}

impl Visibility {
    pub fn as_str(self) -> &'static str {
        match self {
            Visibility::Busy => "BUSY",
            Visibility::Details => "DETAILS",
        }
    }

    pub fn parse(s: &str) -> Option<Visibility> {
        match s.trim().to_ascii_uppercase().as_str() {
            "BUSY" => Some(Visibility::Busy),
            "DETAILS" => Some(Visibility::Details),
            _ => None,
        }
    }
}

/// How the guests of an own event are invited (iCalendar X-KABOOME-INVITE).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Invite {
    /// Nobody is notified; the guest list stays in the encrypted record.
    #[default]
    Private,
    /// A native event with the guests in the home calendar: the provider sends the
    /// invitations. Provider and guests see title, time and the guest list.
    Open,
    /// Like `Open`, plus location and notes.
    OpenDetails,
    /// A native event titled "Kaboome" with only a link back into the app: guests
    /// get the time blocked, provider and guests see the time and the guest list.
    Neutral,
}

impl Invite {
    pub fn as_str(self) -> &'static str {
        match self {
            Invite::Private => "PRIVATE",
            Invite::Open => "OPEN",
            Invite::OpenDetails => "OPEN-DETAILS",
            Invite::Neutral => "NEUTRAL",
        }
    }

    pub fn parse(s: &str) -> Option<Invite> {
        match s.trim().to_ascii_uppercase().as_str() {
            "PRIVATE" => Some(Invite::Private),
            "OPEN" => Some(Invite::Open),
            "OPEN-DETAILS" => Some(Invite::OpenDetails),
            "NEUTRAL" => Some(Invite::Neutral),
            _ => None,
        }
    }

    /// How much the invitation shows the provider and the guests (more is higher).
    pub fn revealed(self) -> u8 {
        match self {
            Invite::Private => 0,
            Invite::Neutral => 1,
            Invite::Open => 2,
            Invite::OpenDetails => 3,
        }
    }

    /// Whether the provider sends invitations (a native event with guests).
    pub fn is_native(self) -> bool {
        self != Invite::Private
    }
}

/// Where an event lives: created in Kaboome, or a native Google event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Local,
    Google,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub uid: String,
    pub account: Account,
    pub origin: Origin,
    pub summary: String,
    pub location: String,
    pub description: String,
    pub start: Timestamp,
    pub end: Timestamp,
    pub all_day: bool,
    pub rrule: Option<String>,
    /// Starts of occurrences left out of the series (iCalendar EXDATE), sorted:
    /// deleted ones, and ones that became events of their own.
    pub exdates: Vec<Timestamp>,
    pub transp: Transp,
    pub encrypt: bool,
    pub organizer: Option<String>,
    pub attendees: Vec<Attendee>,
    /// Video call link (Google Meet …), iCalendar CONFERENCE.
    pub conference: Option<String>,
    pub dial_in: crate::meeting::Details,
    /// The event in its calendar's web UI, iCalendar URL.
    pub link: Option<String>,
    /// Native events: whether the signed-in user may change it (organizer, or
    /// guests may modify). Local events are always editable.
    pub editable: bool,
    /// Native events: an invitation (someone else organizes it). Removing it
    /// declines it instead of deleting it. iCalendar X-KABOOME-INVITED.
    pub invited: bool,
    /// Kaboome's own events: the occurrences the user checked off (habit-like),
    /// by their start, sorted. iCalendar X-KABOOME-DONE (UTC list). Always empty
    /// for native events.
    pub done: Vec<Timestamp>,
    /// Kaboome's own events: what was checked off in the checklist of the notes,
    /// per occurrence (see `checklist`). iCalendar X-KABOOME-TICKS. Always empty
    /// for native events.
    pub ticks: Vec<Tick>,
    /// Kaboome's own events: further calendars of the user it also shows in, and
    /// how (iCalendar X-KABOOME-ALSO, `<account>=BUSY|DETAILS`, comma-separated).
    /// The home calendar (`account`) stays the owner; copies are derived by the
    /// sync like blockers. Calendars not listed show it as busy, as always.
    /// Sorted by account, one entry each, never the home calendar.
    pub also: Vec<(Account, Visibility)>,
    /// The calendars at the provider the user released the details for (iCalendar
    /// X-KABOOME-RELEASED, `<account>/<calendar tag>`, comma-separated; see
    /// `calendar_tag`). Another device may use another calendar for the same account:
    /// without its tag here, that one only gets "Blocked". Set by a confirmation
    /// alone, never taken from a file in the folder, and never in a group.
    pub released: Vec<(Account, String)>,
    /// Kaboome's own events with guests: how they are invited. Anything but
    /// `Private` needs guests and no repetition, and puts a native event with
    /// the guests into the home calendar.
    pub invite: Invite,
    /// An event shared in a group with some of its members (`attendees` with
    /// member tags): the member tag of whoever organizes it (X-KABOOME-HOST).
    /// Only the host's devices change it; guests answer with an RSVP record.
    pub host: Option<String>,
    /// Kaboome's own events: the user wants to keep this time (iCalendar
    /// X-KABOOME-PINNED, as for focus time). The assistant does not move the event;
    /// the user still can. Always false for native events.
    pub fixed: bool,
}

/// Someone (or a room) invited to an event, as iCalendar ATTENDEE with parameters.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct Attendee {
    /// `mailto:…`
    pub address: String,
    pub name: String,
    /// iCalendar PARTSTAT: ACCEPTED, DECLINED, TENTATIVE, NEEDS-ACTION (empty: unknown).
    pub status: String,
    /// A room or other resource (CUTYPE=RESOURCE/ROOM).
    pub resource: bool,
    /// ROLE=OPT-PARTICIPANT
    pub optional: bool,
    /// A member of the group the event is shared in: their member tag
    /// (parameter X-KABOOME-TAG, see `group::member_tag`). Empty otherwise.
    #[serde(default)]
    pub tag: String,
}

impl Attendee {
    fn to_prop(&self) -> Prop {
        let mut p = Prop::new("ATTENDEE", &self.address);
        if !self.name.is_empty() {
            p = p.with_param("CN", &self.name);
        }
        if !self.status.is_empty() {
            p = p.with_param("PARTSTAT", &self.status);
        }
        if self.resource {
            p = p.with_param("CUTYPE", "RESOURCE");
        }
        if self.optional {
            p = p.with_param("ROLE", "OPT-PARTICIPANT");
        }
        if !self.tag.is_empty() {
            p = p.with_param("X-KABOOME-TAG", &self.tag);
        }
        p
    }

    fn from_prop(p: &Prop) -> Attendee {
        Attendee {
            address: p.value.clone(),
            name: p.param("CN").unwrap_or_default().to_owned(),
            status: p.param("PARTSTAT").unwrap_or_default().to_ascii_uppercase(),
            resource: p
                .param("CUTYPE")
                .is_some_and(|c| c.eq_ignore_ascii_case("RESOURCE") || c.eq_ignore_ascii_case("ROOM")),
            optional: p.param("ROLE").is_some_and(|r| r.eq_ignore_ascii_case("OPT-PARTICIPANT")),
            tag: p.param("X-KABOOME-TAG").unwrap_or_default().to_owned(),
        }
    }
}

impl Event {
    /// A group event organized by someone else (`host` is not `me`): changed only
    /// by the host's devices; this person answers instead.
    pub fn hosted_by_other(&self, me: &str) -> bool {
        self.host.as_deref().is_some_and(|h| h != me)
    }

    /// A group event this person (`me`) is a guest of or hosts. Group events
    /// without a host are the whole group's.
    pub fn concerns(&self, me: &str) -> bool {
        match &self.host {
            None => true,
            Some(h) => h == me || self.attendees.iter().any(|a| a.tag == me),
        }
    }

    /// Guests the provider would tell about this event who were not told about
    /// `before`: with a native invitation, whoever is new on the guest list.
    pub fn invites_more_than(&self, before: &Event) -> bool {
        let address = |a: &Attendee| a.address.trim().to_lowercase().trim_start_matches("mailto:").to_owned();
        self.origin == Origin::Local
            && self.invite.is_native()
            && self.attendees.iter().any(|a| !before.attendees.iter().any(|b| address(b) == address(a)))
    }

    /// How the event shows in `account`: its own calendar is not asked here.
    pub fn visibility_in(&self, account: Account) -> Option<Visibility> {
        self.also.iter().find(|(a, _)| *a == account).map(|(_, v)| *v)
    }

    /// The calendars that get a plaintext copy: the home calendar when the event
    /// itself is released (`encrypt` off), plus every `Details` target.
    pub fn plaintext_targets(&self) -> Vec<Account> {
        if self.origin != Origin::Local {
            return vec![];
        }
        // A native invitation is readable for the home calendar's provider too.
        let mut out: Vec<Account> =
            (!self.encrypt || self.invite.is_native()).then_some(self.account).into_iter().collect();
        out.extend(self.also.iter().filter(|(_, v)| *v == Visibility::Details).map(|(a, _)| *a));
        out
    }

    /// The calendars that get a copy with details, if released for the one at the
    /// provider (`released`): like `plaintext_targets`, without a native invitation.
    pub fn release_targets(&self) -> Vec<Account> {
        let mut out = self.plaintext_targets();
        out.retain(|a| *a != self.account || !self.encrypt);
        out
    }

    /// Whether the user released the details for exactly this calendar.
    pub fn is_released_to(&self, account: Account, tag: Option<&str>) -> bool {
        tag.is_some_and(|tag| self.released.iter().any(|(a, t)| *a == account && t == tag))
    }

    /// The user confirmed showing the details in this calendar.
    pub fn release_to(&mut self, account: Account, tag: String) {
        self.released.push((account, tag));
        self.normalize_released();
    }

    /// Puts `released` in canonical form: sorted, once each, and only calendars that
    /// still get details. Taken away and chosen again, it has to be confirmed again.
    pub fn normalize_released(&mut self) {
        let targets = self.release_targets();
        self.released.retain(|(a, _)| targets.contains(a));
        self.released.sort();
        self.released.dedup();
    }

    /// Takes over what was released before, for the calendars that had details then
    /// and still do. Whatever stood in `released` is dropped.
    pub fn keep_released(&mut self, before: Option<&Event>) {
        self.released = before.map_or_else(Vec::new, |b| {
            let targets = b.release_targets();
            b.released.iter().filter(|(a, _)| targets.contains(a)).cloned().collect()
        });
        self.normalize_released();
    }

    /// The title in the calendars that show this event: a neutral invitation hides it.
    pub fn title_shown(&self) -> &str {
        if self.invite == Invite::Neutral { "Kaboome" } else { &self.summary }
    }

    /// Puts `also` in canonical form: sorted, one entry per calendar (the more
    /// private choice wins), without the home calendar.
    pub fn normalize_also(&mut self) {
        let home = self.account;
        self.also.retain(|(a, _)| *a != home);
        self.also.sort();
        self.also.dedup_by_key(|(a, _)| *a);
    }

    /// Every occurrence overlapping `from`..`to`; a single one for non-recurring events.
    pub fn occurrences(&self, tz: &TimeZone, from: Timestamp, to: Timestamp) -> Vec<(Timestamp, Timestamp)> {
        match self.rrule.as_deref().map(crate::recur::parse) {
            Some(Ok(rule)) => {
                let mut all = crate::recur::occurrences(&rule, self.start, self.end, tz, from, to);
                all.retain(|(s, _)| self.exdates.binary_search(s).is_err());
                all
            }
            _ if self.end > from && self.start < to => vec![(self.start, self.end)],
            _ => vec![],
        }
    }

    /// Takes the occurrence starting at `occurrence` out of the series and returns
    /// it as an event of its own (new `uid`, no repetition), e.g. to change or
    /// move just that one. Its check mark goes along.
    pub fn detach(&mut self, occurrence: Timestamp, uid: String) -> Event {
        let mut one = self.clone();
        one.uid = uid;
        one.rrule = None;
        one.exdates = vec![];
        one.start = occurrence;
        one.end = occurrence + self.end.duration_since(self.start);
        one.done = if self.is_done_at(occurrence) { vec![occurrence] } else { vec![] };
        one.ticks = self.ticks.iter().filter(|t| t.occurrence == Some(occurrence)).cloned().collect();
        self.ticks.retain(|t| t.occurrence != Some(occurrence));
        self.exclude(occurrence);
        one
    }

    /// Leaves the occurrence starting at `occurrence` out of the series.
    pub fn exclude(&mut self, occurrence: Timestamp) {
        if let Err(i) = self.exdates.binary_search(&occurrence) {
            self.exdates.insert(i, occurrence);
        }
        self.set_done_at(occurrence, false);
    }

    /// Moves the whole series by `by`: start, end, and the occurrences it
    /// refers to (left out, checked off).
    pub fn shift(&mut self, by: SignedDuration) {
        self.start += by;
        self.end += by;
        for t in self.exdates.iter_mut().chain(self.done.iter_mut()) {
            *t += by;
        }
        for t in self.ticks.iter_mut() {
            t.occurrence = t.occurrence.map(|o| o + by);
        }
    }

    /// Whether the occurrence starting at `start` is checked off.
    pub fn is_done_at(&self, start: Timestamp) -> bool {
        self.done.binary_search(&start).is_ok()
    }

    /// Checks the occurrence starting at `start` off, or unchecks it.
    pub fn set_done_at(&mut self, start: Timestamp, done: bool) {
        match (self.done.binary_search(&start), done) {
            (Err(i), true) => self.done.insert(i, start),
            (Ok(i), false) => {
                self.done.remove(i);
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub uid: String,
    pub account: Account,
    pub summary: String,
    pub description: String,
    /// RFC 5545: 1 = highest, 9 = lowest, 0 = undefined.
    pub priority: u8,
    pub duration: SignedDuration,
    pub earliest: Option<Timestamp>,
    pub due: Option<Timestamp>,
    /// The day the user committed to doing it (X-KABOOME-DAY). Kaboome never sets
    /// it on its own: choosing the day is the user's commitment. Focus time is
    /// reserved for the tasks of each day (see `schedule`).
    pub day: Option<Date>,
    /// Optionally, the focus block of that day it is meant for (X-KABOOME-BLOCK).
    /// That block is kept where it is (pinned).
    pub block: Option<String>,
    /// Free category for the task list (iCalendar CATEGORIES, one value). Tasks of
    /// a group are listed under the group anyway.
    pub category: String,
    /// A group's task: who committed to it (their member tag, X-KABOOME-BY).
    /// Focus time is reserved only by that person.
    pub by: Option<String>,
    /// Only recurring series end this way; a plain task that is done is deleted
    /// (what remains is its worked time in the calendar).
    pub done: bool,
    pub encrypt: bool,
    /// A recurring task (habit): `earliest`..`due` is the window of the first
    /// occurrence, and the rule repeats it. Each occurrence is planned like a task
    /// of its own and lapses when its window is over. Requires `earliest` and `due`.
    pub rrule: Option<String>,
    /// Recurring tasks: on how many days of a week it is enough to do it (1 to 7, see
    /// `goal`). iCalendar X-KABOOME-GOAL (`3/WEEK`).
    pub goal: Option<u8>,
    /// Recurring tasks: the occurrences checked off, by window start, sorted.
    /// iCalendar X-KABOOME-DONE (UTC list).
    pub done_at: Vec<Timestamp>,
    /// Recurring tasks: occurrences the user moved to another day (by window
    /// start; the window keeps its times of day). Sorted by start, one day each.
    /// iCalendar X-KABOOME-MOVED (`<UTC start>=<YYYYMMDD>`, comma-separated).
    pub moved: Vec<(Timestamp, Date)>,
    /// What was checked off in the checklist of the notes, see `checklist`.
    /// iCalendar X-KABOOME-TICKS. Sorted, no duplicates.
    pub ticks: Vec<Tick>,
}

/// Separates a recurring task's UID from the start of one occurrence in the
/// UID of that occurrence (`<uid>~<UTC start>`). Never part of a real UID.
pub const OCCURRENCE_SEP: char = '~';

impl Task {
    /// Whether this sets a goal per week that `before` did not have. Not offered yet:
    /// 0.2.0 and older plan without it and drop it when they change the task, so
    /// every device has to be able to read it first.
    pub fn adds_goal(&self, before: Option<&Task>) -> bool {
        self.goal.is_some() && self.goal != before.and_then(|b| b.goal)
    }

    /// Priority used for ordering; undefined sorts like a medium priority.
    pub fn effective_priority(&self) -> u8 {
        if self.priority == 0 { 5 } else { self.priority }
    }

    pub fn is_recurring(&self) -> bool {
        self.rrule.is_some()
    }

    /// Windows (start, end) of the occurrences of a recurring task overlapping
    /// `from`..`to`, without the ones left out. Empty for other tasks.
    pub fn windows(&self, tz: &TimeZone, from: Timestamp, to: Timestamp) -> Vec<(Timestamp, Timestamp)> {
        let (Some(rule), Some(start), Some(end)) = (self.rrule.as_deref(), self.earliest, self.due) else {
            return vec![];
        };
        match crate::recur::parse(rule) {
            Ok(rule) => crate::recur::occurrences(&rule, start, end, tz, from, to),
            Err(_) => vec![],
        }
    }

    /// The day the occurrence starting at `start` was moved to, if it was.
    pub fn moved_to(&self, start: Timestamp) -> Option<Date> {
        self.moved.iter().find(|(s, _)| *s == start).map(|(_, d)| *d)
    }

    /// Moves an occurrence to `day` (`None`, or its own day: back where it was).
    pub fn set_moved(&mut self, start: Timestamp, day: Option<Date>, tz: &TimeZone) {
        self.moved.retain(|(s, _)| *s != start);
        if let Some(d) = day.filter(|d| *d != start.to_zoned_datetime(tz.clone()).date()) {
            self.moved.push((start, d));
            self.moved.sort();
        }
    }

    /// The window of the occurrence starting at `start`: on the day it was moved
    /// to, at the same times of day.
    pub fn occurrence_window(&self, start: Timestamp, tz: &TimeZone) -> (Timestamp, Timestamp) {
        let len = match (self.earliest, self.due) {
            (Some(s), Some(d)) => d.duration_since(s),
            _ => SignedDuration::from_hours(24),
        };
        let shifted = self.moved_to(start).and_then(|day| {
            let z = start.to_zoned_datetime(tz.clone());
            z.with().date(day).build().ok().map(|z| z.timestamp())
        });
        let s = shifted.unwrap_or(start);
        (s, s + len)
    }

    /// Like `windows`, with moved occurrences on their new days: (start that
    /// identifies the occurrence, window start, window end), by window start.
    pub fn planned_windows(
        &self,
        tz: &TimeZone,
        from: Timestamp,
        to: Timestamp,
    ) -> Vec<(Timestamp, Timestamp, Timestamp)> {
        if self.moved.is_empty() {
            return self.windows(tz, from, to).into_iter().map(|(s, e)| (s, s, e)).collect();
        }
        let margin = SignedDuration::from_hours(24 * 32);
        let mut out: Vec<_> = self
            .windows(tz, from - margin, to + margin)
            .into_iter()
            .map(|(k, _)| {
                let (s, e) = self.occurrence_window(k, tz);
                (k, s, e)
            })
            .filter(|(_, s, e)| *s < to && *e > from)
            .collect();
        out.sort_by_key(|(_, s, _)| *s);
        out
    }

    /// `occurrence`, on the day it was moved to.
    pub fn occurrence_in(&self, start: Timestamp, tz: &TimeZone) -> Task {
        let mut o = self.occurrence(start);
        let (s, e) = self.occurrence_window(start, tz);
        (o.earliest, o.due) = (Some(s), Some(e));
        o
    }

    /// The occurrence of a recurring task whose window starts at `start`, as a
    /// task of its own: what the scheduler plans and the work is booked on.
    pub fn occurrence(&self, start: Timestamp) -> Task {
        let len = match (self.earliest, self.due) {
            (Some(s), Some(d)) => d.duration_since(s),
            _ => SignedDuration::from_hours(24),
        };
        Task {
            uid: format!("{}{OCCURRENCE_SEP}{}", self.uid, fmt_utc(start)),
            // Routines need no commitment: each occurrence belongs to its day.
            day: self.day,
            earliest: Some(start),
            due: Some(start + len),
            rrule: None,
            goal: None,
            done: self.done || self.done_at.binary_search(&start).is_ok(),
            done_at: vec![],
            moved: vec![],
            ..self.clone()
        }
    }

    /// The day of a routine that is meant by something between `from` and `to`: the one whose
    /// window it falls into, else the nearest one of that date, and an open one before one
    /// that is done. The error says that there is none.
    pub fn day_meant(&self, tz: &TimeZone, from: Timestamp, to: Timestamp) -> Result<Timestamp, String> {
        let day = crate::schedule::day_of(from, tz);
        let around = SignedDuration::from_hours(48);
        // Between the work and the window; nothing if they touch.
        let gap =
            |s: Timestamp, e: Timestamp| s.duration_since(to).max(from.duration_since(e)).max(SignedDuration::ZERO);
        self.planned_windows(tz, from - around, to + around)
            .into_iter()
            .filter(|(_, s, e)| {
                gap(*s, *e).is_zero() || [*s, *e].iter().any(|at| crate::schedule::day_of(*at, tz) == day)
            })
            // One that only ends when the work begins is not the one it falls into.
            .min_by_key(|(start, s, e)| (gap(*s, *e), *e <= from, self.done_at.contains(start), *s))
            .map(|(start, _, _)| start)
            .ok_or_else(|| t!("vault.routineNotOnDay", title = self.summary, day = day))
    }

    /// Whether one of the days of this routine begins at `start` by its rule.
    pub fn has_occurrence(&self, start: Timestamp, tz: &TimeZone) -> bool {
        self.windows(tz, start, start + SignedDuration::from_secs(1)).iter().any(|(s, _)| *s == start)
    }

    /// The date on which the occurrence `start` is planned: where it was moved, else its own.
    pub fn date_of(&self, start: Timestamp, tz: &TimeZone) -> Date {
        self.moved_to(start).unwrap_or_else(|| crate::schedule::day_of(start, tz))
    }

    /// Checks an occurrence off, or unchecks it.
    pub fn set_done_at(&mut self, start: Timestamp, done: bool) {
        match (self.done_at.binary_search(&start), done) {
            (Err(i), true) => self.done_at.insert(i, start),
            (Ok(i), false) => {
                self.done_at.remove(i);
            }
            _ => {}
        }
    }
}

/// `<uid>~<UTC start>` → (`uid`, start); `None` for UIDs of real items.
pub fn split_occurrence(uid: &str) -> Option<(&str, Timestamp)> {
    let (series, start) = uid.split_once(OCCURRENCE_SEP)?;
    let dt = DateTime::strptime("%Y%m%dT%H%M%SZ", start).ok()?;
    Some((series, dt.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp()))
}

/// What a block stands for: the plan, or what really happened.
/// iCalendar X-KABOOME-STATUS (absent = planned).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlockStatus {
    /// Placed by the scheduler (or by hand, then pinned). Once it is over without
    /// work on it, it is "missed": kept for the record, but not counted.
    #[default]
    Planned,
    /// Work on the task started at `start` and still goes on; `end` equals `start`
    /// until it stops. At most one block is running.
    Running,
    /// Work really done from `start` to `end`. Never moved by the scheduler.
    Worked,
}

impl BlockStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            BlockStatus::Planned => "planned",
            BlockStatus::Running => "running",
            BlockStatus::Worked => "worked",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub uid: String,
    /// The task worked on (worked and running blocks). Planned blocks are focus
    /// time and belong to no task: what to do in them is chosen when they begin.
    /// A worked block outlives its task (done tasks are deleted), so it carries
    /// the title itself.
    pub task_uid: Option<String>,
    pub account: Account,
    pub summary: String,
    pub start: Timestamp,
    pub end: Timestamp,
    pub transp: Transp,
    pub pinned: bool,
    pub status: BlockStatus,
}

impl Block {
    /// Focus time: planned, for no task in particular.
    pub fn is_focus(&self) -> bool {
        self.status == BlockStatus::Planned && self.task_uid.is_none()
    }

    pub fn is_for(&self, task_uid: &str) -> bool {
        self.task_uid.as_deref() == Some(task_uid)
    }

    /// Real work (done or going on), as opposed to the plan.
    pub fn is_actual(&self) -> bool {
        self.status != BlockStatus::Planned
    }

    /// A planned block that is over without anyone working on it.
    pub fn is_missed(&self, now: Timestamp) -> bool {
        self.status == BlockStatus::Planned && self.end <= now
    }

    /// The time span as of `now`: a running block reaches up to `now`.
    pub fn span(&self, now: Timestamp) -> (Timestamp, Timestamp) {
        match self.status {
            BlockStatus::Running => (self.start, now.max(self.start)),
            _ => (self.start, self.end),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Event(Event),
    Task(Task),
    Block(Block),
    State(State),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Event,
    Task,
    Block,
    State,
}

/// A state the user is in for a while (sick, away from home, looking after the
/// kids …), with what it changes. iCalendar VEVENT with X-KABOOME-KIND:state in
/// `states/`. The rules are learned in conversations with the assistant and can
/// be read and corrected like any other item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub uid: String,
    pub summary: String,
    pub description: String,
    pub start: Timestamp,
    /// `None`: until further notice (only without repetition).
    pub end: Option<Timestamp>,
    /// Repeats like an event (RRULE), e.g. "every Monday 18–20 at the club".
    /// Needs `end`: it gives the length of each occurrence.
    pub rrule: Option<String>,
    pub rules: Vec<Rule>,
}

/// What a state changes while it lasts (X-KABOOME-RULE).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    /// `pause=<task uid>`: a recurring task is left out.
    Pause(String),
    /// `effort=<task uid>/<duration>`: a recurring task takes this long instead.
    Effort(String, SignedDuration),
    /// `nofocus`: no focus time is reserved.
    NoFocus,
    /// `focusmax=<duration>`: at most this much focus time per day.
    FocusMax(SignedDuration),
    /// `focushours=<weekdays>/<from>-<to>`: focus time only within these hours.
    /// Several of them add up; days none of them names get no focus time. If `to`
    /// is before `from`, they end on the next day (see `FocusHours`).
    FocusHours(FocusHours),
}

/// The UID of the working hours a user set in the app: a state without an end
/// whose rules are `focushours`. One UID for every device, so that it stays one
/// record; the app shows it in the settings instead of the calendar.
pub const FOCUS_HOURS_UID: &str = "focus-hours";

/// Hours of the day on some weekdays. With `to` before `from` they cross midnight:
/// `MO/22:00-06:00` ends on Tuesday at six, and all of it counts to Monday.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FocusHours {
    /// Bit 0 is Monday, bit 6 Sunday.
    days: u8,
    /// Minutes after midnight, `from != to`, `from < 1440`, `0 < to <= 1440`.
    from: u16,
    to: u16,
}

const WEEKDAYS: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];

impl FocusHours {
    /// `days`: 0 is Monday. `None` without a day, or if start and end are the same.
    pub fn new(days: impl IntoIterator<Item = u8>, from: u16, to: u16) -> Option<FocusHours> {
        let days = days.into_iter().filter(|d| *d < 7).fold(0u8, |m, d| m | 1 << d);
        // Until midnight is 24:00, however it was written: versions before the
        // hours could cross midnight read that too.
        let to = if to == 0 { 1440 } else { to };
        (days != 0 && from != to && from < 1440 && to <= 1440).then_some(FocusHours { days, from, to })
    }

    /// Whether they end on the day after the one they begin on.
    pub fn over_midnight(&self) -> bool {
        self.to < self.from
    }

    pub fn days(&self) -> impl Iterator<Item = u8> + '_ {
        (0..7).filter(|d| self.days & 1 << d != 0)
    }

    /// From and to in minutes after midnight.
    pub fn span(&self) -> (u16, u16) {
        (self.from, self.to)
    }

    fn encode(&self) -> String {
        let days: Vec<&str> = self.days().map(|d| WEEKDAYS[d as usize]).collect();
        format!("{}/{}-{}", days.join(","), hour_min(self.from), hour_min(self.to))
    }

    fn decode(s: &str) -> Option<FocusHours> {
        let (days, hours) = s.split_once('/')?;
        let (from, to) = hours.split_once('-')?;
        let days = days
            .split(',')
            .map(|d| WEEKDAYS.iter().position(|w| w.eq_ignore_ascii_case(d.trim())).map(|i| i as u8))
            .collect::<Option<Vec<u8>>>()?;
        FocusHours::new(days, parse_hour_min(from)?, parse_hour_min(to)?)
    }
}

/// `09:30`; the end of a day is `24:00`.
pub fn hour_min(m: u16) -> String {
    format!("{:02}:{:02}", m / 60, m % 60)
}

pub fn parse_hour_min(s: &str) -> Option<u16> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m): (u16, u16) = (h.parse().ok()?, m.parse().ok()?);
    (h <= 24 && m < 60 && h * 60 + m <= 1440).then_some(h * 60 + m)
}

impl Rule {
    pub fn encode(&self) -> String {
        match self {
            Rule::Pause(uid) => format!("pause={uid}"),
            Rule::Effort(uid, d) => format!("effort={uid}/{}", fmt_duration(*d)),
            Rule::NoFocus => "nofocus".into(),
            Rule::FocusMax(d) => format!("focusmax={}", fmt_duration(*d)),
            Rule::FocusHours(h) => format!("focushours={}", h.encode()),
        }
    }

    pub fn decode(s: &str) -> Option<Rule> {
        let s = s.trim();
        if s.eq_ignore_ascii_case("nofocus") {
            return Some(Rule::NoFocus);
        }
        let (k, v) = s.split_once('=')?;
        match k.trim().to_ascii_lowercase().as_str() {
            "pause" if !v.trim().is_empty() => Some(Rule::Pause(v.trim().to_owned())),
            "effort" => {
                let (uid, d) = v.rsplit_once('/')?;
                let d = parse_duration(d)?;
                (!uid.trim().is_empty() && d > SignedDuration::ZERO).then(|| Rule::Effort(uid.trim().to_owned(), d))
            }
            "focusmax" => parse_duration(v).map(Rule::FocusMax),
            "focushours" => FocusHours::decode(v).map(Rule::FocusHours),
            _ => None,
        }
    }
}

impl State {
    /// Whether this sets hours over midnight that `before` did not have. Not offered
    /// yet: 0.2.0-rc.2 and older stop syncing at such a record, so every device has to
    /// be able to read it first. What a later version wrote is planned with and kept.
    pub fn adds_night_hours(&self, before: Option<&State>) -> bool {
        let night = |r: &&Rule| matches!(r, Rule::FocusHours(h) if h.over_midnight());
        self.rules.iter().filter(night).any(|r| before.is_none_or(|b| !b.rules.contains(r)))
    }

    /// Every occurrence overlapping `from`..`to`; `None` as end: until further notice.
    pub fn occurrences(&self, tz: &TimeZone, from: Timestamp, to: Timestamp) -> Vec<(Timestamp, Option<Timestamp>)> {
        match (self.rrule.as_deref().map(crate::recur::parse), self.end) {
            (Some(Ok(rule)), Some(end)) => crate::recur::occurrences(&rule, self.start, end, tz, from, to)
                .into_iter()
                .map(|(s, e)| (s, Some(e)))
                .collect(),
            _ if self.start < to && self.end.is_none_or(|e| e > from) => vec![(self.start, self.end)],
            _ => vec![],
        }
    }

    /// Whether the state holds at `t`.
    pub fn covers(&self, t: Timestamp, tz: &TimeZone) -> bool {
        self.occurrences(tz, t, t + SignedDuration::from_nanos(1)).iter().any(|(s, _)| *s <= t)
    }

    /// Whether the state holds at any time in `from`..`to`.
    pub fn overlaps(&self, from: Timestamp, to: Timestamp, tz: &TimeZone) -> bool {
        !self.occurrences(tz, from, to).is_empty()
    }
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Event => "event",
            Kind::Task => "task",
            Kind::Block => "block",
            Kind::State => "state",
        }
    }
}

impl Item {
    pub fn uid(&self) -> &str {
        match self {
            Item::Event(e) => &e.uid,
            Item::Task(t) => &t.uid,
            Item::Block(b) => &b.uid,
            Item::State(s) => &s.uid,
        }
    }

    pub fn kind(&self) -> Kind {
        match self {
            Item::Event(_) => Kind::Event,
            Item::Task(_) => Kind::Task,
            Item::Block(_) => Kind::Block,
            Item::State(_) => Kind::State,
        }
    }

    pub fn summary(&self) -> &str {
        match self {
            Item::Event(e) => &e.summary,
            Item::Task(t) => &t.summary,
            Item::Block(b) => &b.summary,
            Item::State(s) => &s.summary,
        }
    }

    /// Path relative to the data folder.
    pub fn rel_path(&self) -> String {
        match self {
            Item::Event(e) => format!("calendars/{}/{}.ics", e.account.as_str(), file_stem(&e.uid)),
            Item::Task(t) => format!("tasks/{}.ics", file_stem(&t.uid)),
            Item::Block(b) => format!("blocks/{}.ics", file_stem(&b.uid)),
            Item::State(s) => format!("states/{}.ics", file_stem(&s.uid)),
        }
    }

    /// Whether this item asks to be pushed to Google in plaintext.
    pub fn wants_plaintext(&self) -> bool {
        match self {
            Item::Event(e) => !e.plaintext_targets().is_empty(),
            Item::Task(t) => !t.encrypt,
            Item::Block(_) | Item::State(_) => false,
        }
    }

    /// The calendars this item puts plaintext into (events: see
    /// `Event::plaintext_targets`; tasks: their own).
    pub fn plaintext_targets(&self) -> Vec<Account> {
        match self {
            Item::Event(e) => e.plaintext_targets(),
            Item::Task(t) if !t.encrypt => vec![t.account],
            _ => vec![],
        }
    }

    /// Canonical file content. `tz` is the zone all-day dates are expressed in.
    pub fn to_ics(&self, tz: &TimeZone) -> String {
        let mut cal = Component::new("VCALENDAR");
        cal.push(Prop::new("VERSION", "2.0"));
        cal.push(Prop::new("PRODID", "-//kaboome//kaboome//DE"));
        cal.children.push(self.to_component(tz));
        ics::write(&cal)
    }

    fn to_component(&self, tz: &TimeZone) -> Component {
        match self {
            Item::Event(e) => {
                let mut c = Component::new("VEVENT");
                c.push(Prop::new("UID", &e.uid));
                c.push(Prop::new("DTSTAMP", DTSTAMP));
                c.push_text("SUMMARY", &e.summary);
                push_text_opt(&mut c, "LOCATION", &e.location);
                push_text_opt(&mut c, "DESCRIPTION", &e.description);
                if e.all_day {
                    c.push(Prop::new("DTSTART", fmt_date(e.start, tz)).with_param("VALUE", "DATE"));
                    c.push(Prop::new("DTEND", fmt_date(e.end, tz)).with_param("VALUE", "DATE"));
                } else {
                    c.push(Prop::new("DTSTART", fmt_utc(e.start)));
                    c.push(Prop::new("DTEND", fmt_utc(e.end)));
                }
                if let Some(r) = &e.rrule {
                    c.push(Prop::new("RRULE", r));
                    if !e.exdates.is_empty() {
                        let p = if e.all_day {
                            let days: Vec<String> = e.exdates.iter().map(|t| fmt_date(*t, tz)).collect();
                            Prop::new("EXDATE", days.join(",")).with_param("VALUE", "DATE")
                        } else {
                            Prop::new("EXDATE", e.exdates.iter().map(|t| fmt_utc(*t)).collect::<Vec<_>>().join(","))
                        };
                        c.push(p);
                    }
                }
                c.push(transp_prop(e.transp));
                if let Some(o) = &e.organizer {
                    c.push(Prop::new("ORGANIZER", o));
                }
                for a in &e.attendees {
                    c.push(a.to_prop());
                }
                if let Some(url) = &e.conference {
                    c.push(Prop::new("CONFERENCE", url).with_param("VALUE", "URI"));
                }
                if let Some(id) = &e.dial_in.id {
                    c.push_text("X-KABOOME-MEETING-ID", id);
                }
                for phone in &e.dial_in.phones {
                    c.push_text("X-KABOOME-DIAL-IN", phone);
                }
                if let Some(url) = &e.link {
                    c.push(Prop::new("URL", url));
                }
                if e.origin == Origin::Google {
                    c.push(Prop::new("X-KABOOME-ORIGIN", "google"));
                    c.push(bool_prop("X-KABOOME-EDITABLE", e.editable));
                    if e.invited {
                        c.push(bool_prop("X-KABOOME-INVITED", true));
                    }
                } else {
                    c.push(bool_prop("X-KABOOME-ENCRYPT", e.encrypt));
                    if !e.done.is_empty() {
                        let list: Vec<String> = e.done.iter().map(|t| fmt_utc(*t)).collect();
                        c.push(Prop::new("X-KABOOME-DONE", list.join(",")));
                    }
                    if !e.ticks.is_empty() {
                        let list: Vec<String> = e.ticks.iter().map(Tick::encode).collect();
                        c.push(Prop::new("X-KABOOME-TICKS", list.join(",")));
                    }
                    if !e.also.is_empty() {
                        let list: Vec<String> = e.also.iter().map(|(a, v)| format!("{a}={}", v.as_str())).collect();
                        c.push(Prop::new("X-KABOOME-ALSO", list.join(",")));
                    }
                    if !e.released.is_empty() {
                        let list: Vec<String> = e.released.iter().map(|(a, t)| format!("{a}/{t}")).collect();
                        c.push(Prop::new("X-KABOOME-RELEASED", list.join(",")));
                    }
                    if e.invite.is_native() {
                        c.push(Prop::new("X-KABOOME-INVITE", e.invite.as_str()));
                    }
                    if let Some(h) = &e.host {
                        c.push(Prop::new("X-KABOOME-HOST", h));
                    }
                    if e.fixed {
                        c.push(bool_prop("X-KABOOME-PINNED", true));
                    }
                }
                c
            }
            Item::Task(t) => {
                let mut c = Component::new("VTODO");
                c.push(Prop::new("UID", &t.uid));
                c.push(Prop::new("DTSTAMP", DTSTAMP));
                c.push_text("SUMMARY", &t.summary);
                push_text_opt(&mut c, "DESCRIPTION", &t.description);
                if let Some(s) = t.earliest {
                    c.push(Prop::new("DTSTART", fmt_utc(s)));
                }
                if let Some(d) = t.due {
                    c.push(Prop::new("DUE", fmt_utc(d)));
                }
                c.push(Prop::new("PRIORITY", t.priority.to_string()));
                c.push(Prop::new("STATUS", if t.done { "COMPLETED" } else { "NEEDS-ACTION" }));
                if !t.category.is_empty() {
                    c.push_text("CATEGORIES", &t.category);
                }
                c.push(Prop::new("X-KABOOME-ACCOUNT", t.account.as_str()));
                c.push(Prop::new("X-KABOOME-DURATION", fmt_duration(t.duration)));
                if let Some(d) = t.day {
                    c.push(Prop::new("X-KABOOME-DAY", d.strftime("%Y%m%d").to_string()).with_param("VALUE", "DATE"));
                }
                if let Some(b) = &t.block {
                    c.push(Prop::new("X-KABOOME-BLOCK", b));
                }
                if let Some(b) = &t.by {
                    c.push(Prop::new("X-KABOOME-BY", b));
                }
                c.push(bool_prop("X-KABOOME-ENCRYPT", t.encrypt));
                if let Some(r) = &t.rrule {
                    c.push(Prop::new("RRULE", r));
                }
                if let (Some(n), true) = (t.goal, t.rrule.is_some()) {
                    c.push(Prop::new("X-KABOOME-GOAL", crate::goal::encode(n)));
                }
                if !t.done_at.is_empty() {
                    let list: Vec<String> = t.done_at.iter().map(|t| fmt_utc(*t)).collect();
                    c.push(Prop::new("X-KABOOME-DONE", list.join(",")));
                }
                if !t.ticks.is_empty() {
                    let list: Vec<String> = t.ticks.iter().map(Tick::encode).collect();
                    c.push(Prop::new("X-KABOOME-TICKS", list.join(",")));
                }
                if !t.moved.is_empty() {
                    let list: Vec<String> =
                        t.moved.iter().map(|(s, d)| format!("{}={}", fmt_utc(*s), d.strftime("%Y%m%d"))).collect();
                    c.push(Prop::new("X-KABOOME-MOVED", list.join(",")));
                }
                c
            }
            Item::Block(b) => {
                let mut c = Component::new("VEVENT");
                c.push(Prop::new("UID", &b.uid));
                c.push(Prop::new("DTSTAMP", DTSTAMP));
                c.push_text("SUMMARY", &b.summary);
                c.push(Prop::new("DTSTART", fmt_utc(b.start)));
                c.push(Prop::new("DTEND", fmt_utc(b.end)));
                c.push(transp_prop(b.transp));
                if let Some(t) = &b.task_uid {
                    c.push(Prop::new("RELATED-TO", t));
                }
                c.push(Prop::new("X-KABOOME-KIND", "block"));
                c.push(Prop::new("X-KABOOME-ACCOUNT", b.account.as_str()));
                c.push(bool_prop("X-KABOOME-PINNED", b.pinned));
                if b.status != BlockStatus::Planned {
                    c.push(Prop::new("X-KABOOME-STATUS", b.status.as_str().to_ascii_uppercase()));
                }
                c
            }
            Item::State(st) => {
                let mut c = Component::new("VEVENT");
                c.push(Prop::new("UID", &st.uid));
                c.push(Prop::new("DTSTAMP", DTSTAMP));
                c.push_text("SUMMARY", &st.summary);
                push_text_opt(&mut c, "DESCRIPTION", &st.description);
                c.push(Prop::new("DTSTART", fmt_utc(st.start)));
                if let Some(e) = st.end {
                    c.push(Prop::new("DTEND", fmt_utc(e)));
                }
                if let Some(r) = &st.rrule {
                    c.push(Prop::new("RRULE", r));
                }
                c.push(Prop::new("TRANSP", "TRANSPARENT"));
                c.push(Prop::new("X-KABOOME-KIND", "state"));
                for r in &st.rules {
                    c.push(Prop::new("X-KABOOME-RULE", r.encode()));
                }
                c
            }
        }
    }

    /// Parses a file from the data folder. `rel_path` decides the account of events
    /// and must match where the item belongs. Floating times are read in `tz`.
    pub fn from_ics(text: &str, rel_path: &str, tz: &TimeZone) -> Result<Item, String> {
        let root = ics::parse(text).map_err(|e| e.to_string())?;
        let comp = if root.name == "VCALENDAR" {
            let mut items = root.children.iter().filter(|c| c.name == "VEVENT" || c.name == "VTODO");
            let first = items.next().ok_or_else(|| t!("item.noEntry"))?;
            if items.next().is_some() {
                return Err(t!("item.multiple"));
            }
            first.clone()
        } else {
            root
        };
        // Older versions used German folder names (`calendars/privat/`).
        let rel_path = &*modern_path(rel_path);
        let item = from_component(&comp, rel_path, tz)?;
        // Before long UIDs got shortened file names, the path was always `<UID>.ics`;
        // snapshots, records and copies from that time still carry it.
        let legacy = item.rel_path().rsplit_once('/').map(|(dir, _)| format!("{dir}/{}.ics", item.uid()));
        if item.rel_path() != rel_path && legacy.as_deref() != Some(rel_path) {
            return Err(t!("item.wrongPlace", want = item.rel_path(), have = rel_path));
        }
        Ok(item)
    }
}

impl Item {
    /// The calendar the item belongs to (states: the private one).
    pub fn account(&self) -> Account {
        match self {
            Item::Event(e) => e.account,
            Item::Task(t) => t.account,
            Item::Block(b) => b.account,
            Item::State(_) => Account::PRIVATE,
        }
    }

    /// The same item in another calendar (states stay where they are). Into or out of
    /// a group's record: which calendars it was released for is nobody else's business.
    pub fn with_account(mut self, a: Account) -> Item {
        match &mut self {
            Item::Event(e) => {
                e.account = a;
                e.released.clear();
            }
            Item::Task(t) => t.account = a,
            Item::Block(b) => b.account = a,
            Item::State(_) => {}
        }
        self
    }

    /// Native events of older versions had UIDs after the German account names
    /// (`privat-<id>`); they now follow the account id (`private-<id>`).
    pub fn modernize(self) -> Item {
        match self {
            Item::Event(mut e) if e.origin == Origin::Google => {
                if let Some(rest) = legacy_native_rest(&e.uid) {
                    e.uid = format!("{}-{rest}", e.account);
                }
                Item::Event(e)
            }
            other => other,
        }
    }
}

/// `privat-x` / `beruflich-x` → `x`.
pub fn legacy_native_rest(uid: &str) -> Option<&str> {
    uid.strip_prefix("privat-").or_else(|| uid.strip_prefix("beruflich-"))
}

/// A path with the folder names of older versions (`calendars/privat/…`,
/// `calendars/beruflich/…`) in today's form.
pub fn modern_path(rel: &str) -> std::borrow::Cow<'_, str> {
    if let Some(rest) = rel.strip_prefix("calendars/")
        && let Some((dir, file)) = rest.split_once('/')
        && let Some(a) = Account::legacy(dir)
    {
        return format!("calendars/{a}/{file}").into();
    }
    rel.into()
}

/// Fixed DTSTAMP: it is required by RFC 5545 but carries no meaning here, and a
/// changing value would make every rewrite look like a change.
const DTSTAMP: &str = "20260101T000000Z";

fn from_component(c: &Component, rel_path: &str, tz: &TimeZone) -> Result<Item, String> {
    let uid = c.value("UID").ok_or_else(|| t!("item.uidMissing"))?.trim().to_owned();
    if uid.is_empty() || !uid.chars().all(|ch| ch.is_ascii_alphanumeric() || "-_.@".contains(ch)) {
        return Err(t!("item.uidInvalid", uid = format!("{uid:?}")));
    }
    let summary = c.text("SUMMARY").unwrap_or_default();

    match c.name.as_str() {
        "VTODO" => {
            let duration = req_duration(c, "X-KABOOME-DURATION")?;
            if duration <= SignedDuration::ZERO {
                return Err("X-KABOOME-DURATION must be positive".into());
            }
            // X-KABOOME-MIN-CHUNK / MAX-CHUNK of older versions are ignored: tasks are
            // no longer planned in pieces of their own, only focus time is.
            let day = match c.value("X-KABOOME-DAY") {
                Some(v) => Some(
                    Date::strptime("%Y%m%d", v.trim())
                        .map_err(|_| t!("item.time", name = "X-KABOOME-DAY", value = format!("{v:?}")))?,
                ),
                None => None,
            };
            let priority: u8 = match c.value("PRIORITY") {
                Some(p) => p.trim().parse().ok().filter(|p| *p <= 9).ok_or_else(|| t!("item.priority"))?,
                None => 0,
            };
            let earliest = opt_time(c, "DTSTART", tz)?;
            let due = opt_time(c, "DUE", tz)?;
            if let (Some(s), Some(d)) = (earliest, due)
                && s >= d
            {
                return Err(t!("item.startBeforeDue"));
            }
            let rrule = match c.value("RRULE") {
                Some(r) => {
                    crate::recur::parse(r).map_err(|e| t!("item.rrule", error = e))?;
                    if earliest.is_none() || due.is_none() {
                        return Err(t!("item.recurringWindow"));
                    }
                    Some(r.to_owned())
                }
                None => None,
            };
            let goal = match c.value("X-KABOOME-GOAL") {
                // Two devices can bring this about: one ends the repetition while the other sets a
                // goal. Refusing it would make the merge drop everything else one of them changed.
                _ if rrule.is_none() => None,
                Some(g) => Some(crate::goal::decode(g).ok_or_else(|| t!("item.goal", value = format!("{g:?}")))?),
                None => None,
            };
            let description = c.text("DESCRIPTION").unwrap_or_default();
            let entries = crate::checklist::parse(&description).map_err(|e| e.to_string())?;
            if rrule.is_none() && crate::checklist::needs_occurrence(&entries) {
                return Err(t!("item.timeOfDayNeedsRecurring"));
            }
            let ticks = ticks_list(c)?;
            Ok(Item::Task(Task {
                uid,
                account: account_prop(c)?,
                summary,
                description,
                priority,
                duration,
                earliest,
                due,
                day,
                block: c.value("X-KABOOME-BLOCK").map(|b| b.trim().to_owned()).filter(|b| !b.is_empty()),
                category: c.text("CATEGORIES").map(|s| s.trim().to_owned()).unwrap_or_default(),
                by: c.value("X-KABOOME-BY").map(|b| b.trim().to_owned()).filter(|b| !b.is_empty()),
                done: matches!(c.value("STATUS"), Some("COMPLETED" | "CANCELLED")),
                encrypt: bool_value(c, "X-KABOOME-ENCRYPT", true)?,
                rrule,
                goal,
                done_at: done_list(c)?,
                moved: moved_list(c)?,
                ticks,
            }))
        }
        "VEVENT" => {
            let (start, start_is_date) = req_time(c, "DTSTART", tz)?;
            let transp = match c.value("TRANSP") {
                Some("TRANSPARENT") => Transp::Free,
                Some("OPAQUE") | None => Transp::Busy,
                Some(t) => return Err(t!("item.transp", value = format!("{t:?}"))),
            };
            if c.value("X-KABOOME-KIND") == Some("state") {
                let mut rules = Vec::new();
                for p in c.props.iter().filter(|p| p.name == "X-KABOOME-RULE") {
                    rules
                        .push(Rule::decode(&p.value).ok_or_else(|| t!("item.rule", value = format!("{:?}", p.value)))?);
                }
                let end = opt_time(c, "DTEND", tz)?;
                if end.is_some_and(|e| e <= start) {
                    return Err(t!("item.endAfterStart"));
                }
                let rrule = match c.value("RRULE") {
                    Some(r) => {
                        crate::recur::parse(r).map_err(|e| t!("item.rrule", error = e))?;
                        if end.is_none() {
                            return Err(t!("item.endMissing"));
                        }
                        Some(r.to_owned())
                    }
                    None => None,
                };
                return Ok(Item::State(State {
                    uid,
                    summary,
                    description: c.text("DESCRIPTION").unwrap_or_default(),
                    start,
                    end,
                    rrule,
                    rules,
                }));
            }
            let end = match opt_time(c, "DTEND", tz)? {
                Some(e) => e,
                None if start_is_date => start + SignedDuration::from_hours(24),
                None => return Err(t!("item.endMissing")),
            };
            // Zero length is allowed: Google has such events (reminders, points in time).
            if end < start {
                return Err(t!("item.endAfterStart"));
            }
            if c.value("X-KABOOME-KIND") == Some("block") {
                let task_uid = c.value("RELATED-TO").map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
                let status = match c.value("X-KABOOME-STATUS").map(str::to_ascii_uppercase).as_deref() {
                    None | Some("PLANNED") => BlockStatus::Planned,
                    Some("RUNNING") => BlockStatus::Running,
                    Some("WORKED") => BlockStatus::Worked,
                    Some(v) => return Err(t!("item.blockStatus", value = format!("{v:?}"))),
                };
                if status != BlockStatus::Planned && task_uid.is_none() {
                    return Err(t!("item.blockTask"));
                }
                return Ok(Item::Block(Block {
                    uid,
                    task_uid,
                    account: account_prop(c)?,
                    summary,
                    start,
                    end,
                    transp,
                    pinned: bool_value(c, "X-KABOOME-PINNED", false)?,
                    status,
                }));
            }
            let account = rel_path
                .strip_prefix("calendars/")
                .and_then(|r| r.split('/').next())
                .and_then(Account::parse)
                .ok_or_else(|| t!("item.eventFolder"))?;
            let origin = match c.value("X-KABOOME-ORIGIN") {
                Some("google") => Origin::Google,
                None => Origin::Local,
                Some(o) => return Err(t!("item.origin", value = format!("{o:?}"))),
            };
            let mut e = Event {
                uid,
                account,
                origin,
                summary,
                location: c.text("LOCATION").unwrap_or_default(),
                description: c.text("DESCRIPTION").unwrap_or_default(),
                start,
                end,
                all_day: start_is_date,
                rrule: match c.value("RRULE") {
                    Some(r) => {
                        crate::recur::parse(r).map_err(|e| t!("item.rrule", error = e))?;
                        Some(r.to_owned())
                    }
                    None => None,
                },
                exdates: exdates(c, tz)?,
                transp,
                encrypt: origin == Origin::Local && bool_value(c, "X-KABOOME-ENCRYPT", true)?,
                organizer: c.value("ORGANIZER").map(str::to_owned),
                attendees: c.props.iter().filter(|p| p.name == "ATTENDEE").map(Attendee::from_prop).collect(),
                dial_in: crate::meeting::Details {
                    id: c.text("X-KABOOME-MEETING-ID"),
                    phones: c.props.iter().filter(|p| p.name == "X-KABOOME-DIAL-IN")
                        .map(|p| ics::unescape_text(&p.value)).collect(),
                },
                conference: c.value("CONFERENCE").map(str::to_owned),
                link: c.value("URL").map(str::to_owned),
                editable: origin == Origin::Local || bool_value(c, "X-KABOOME-EDITABLE", false)?,
                invited: origin == Origin::Google && bool_value(c, "X-KABOOME-INVITED", false)?,
                done: if origin == Origin::Local { done_list(c)? } else { vec![] },
                ticks: if origin == Origin::Local { ticks_list(c)? } else { vec![] },
                also: if origin == Origin::Local { also_list(c, account)? } else { vec![] },
                released: released_list(c),
                invite: if origin == Origin::Local { invite_value(c)? } else { Invite::Private },
                fixed: origin == Origin::Local && bool_value(c, "X-KABOOME-PINNED", false)?,
                host: c
                    .value("X-KABOOME-HOST")
                    .map(|h| h.trim().to_owned())
                    .filter(|h| origin == Origin::Local && !h.is_empty()),
            };
            e.normalize_released();
            Ok(Item::Event(e))
        }
        other => Err(t!("item.component", name = other)),
    }
}

/// EXDATE: one or more properties, each a comma-separated list in the
/// property's form (UTC, TZID or DATE); returned sorted and without duplicates.
fn exdates(c: &Component, tz: &TimeZone) -> Result<Vec<Timestamp>, String> {
    let mut out = Vec::new();
    for p in c.props.iter().filter(|p| p.name == "EXDATE") {
        for part in p.value.split(',').map(str::trim).filter(|v| !v.is_empty()) {
            let one = Prop { value: part.to_owned(), ..p.clone() };
            let (t, _) =
                parse_time(&one, tz).ok_or_else(|| t!("item.time", name = "EXDATE", value = format!("{part:?}")))?;
            out.push(t);
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// X-KABOOME-TICKS: the checklist log, sorted and without duplicates.
fn ticks_list(c: &Component) -> Result<Vec<Tick>, String> {
    let mut ticks = Vec::new();
    if let Some(v) = c.value("X-KABOOME-TICKS") {
        for part in v.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            ticks.push(Tick::decode(part).ok_or_else(|| t!("item.tick", value = format!("{part:?}")))?);
        }
    }
    crate::checklist::normalize(&mut ticks);
    Ok(ticks)
}

/// X-KABOOME-DONE: comma-separated UTC times, returned sorted and without duplicates.
fn done_list(c: &Component) -> Result<Vec<Timestamp>, String> {
    let Some(v) = c.value("X-KABOOME-DONE") else { return Ok(vec![]) };
    let mut out = Vec::new();
    for part in v.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let p = Prop::new("X-KABOOME-DONE", part);
        let (t, _) = parse_time(&p, &TimeZone::UTC)
            .ok_or_else(|| t!("item.time", name = "X-KABOOME-DONE", value = format!("{part:?}")))?;
        out.push(t);
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// X-KABOOME-INVITE: how guests are invited. A native invitation needs guests
/// and no repetition (one native event per Kaboome event).
fn invite_value(c: &Component) -> Result<Invite, String> {
    let Some(v) = c.value("X-KABOOME-INVITE") else { return Ok(Invite::Private) };
    let invite = Invite::parse(v).ok_or_else(|| t!("item.invite", value = format!("{v:?}")))?;
    if invite.is_native() {
        if !c.props.iter().any(|p| p.name == "ATTENDEE") {
            return Err(t!("item.inviteNoGuests"));
        }
        if c.value("RRULE").is_some() {
            return Err(t!("item.inviteRecurring"));
        }
    }
    Ok(invite)
}

/// X-KABOOME-RELEASED: `<account>/<calendar tag>`, comma-separated. Merged as a set.
/// Anything else in it is left out: then the calendar only shows "Blocked".
fn released_list(c: &Component) -> Vec<(Account, String)> {
    let parts = c.value("X-KABOOME-RELEASED").unwrap_or_default().split(',');
    parts
        .filter_map(|p| p.trim().split_once('/'))
        .filter(|(_, tag)| tag.len() == 32 && tag.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'v').contains(&b)))
        .filter_map(|(a, tag)| Some((Account::parse(a)?, tag.to_owned())))
        .collect()
}

/// Names a calendar at the provider the same way on every device that uses it.
/// `binding`: see `CalendarApi::binding`. Not keyed, so it outlives a new own key;
/// it only travels inside sealed records.
pub fn calendar_tag(p: &dyn crate::crypto::CryptoProvider, binding: &str) -> String {
    let hash = p.sha384(format!("kaboome/calendar\0{binding}").as_bytes());
    data_encoding::BASE32HEX_NOPAD.encode(&hash[..20]).to_ascii_lowercase()
}

/// X-KABOOME-ALSO: `<account>=BUSY|DETAILS`, comma-separated. Merged as a set;
/// if both choices for one calendar survive a merge, `Busy` (the more private
/// one) wins. The home calendar is never listed.
fn also_list(c: &Component, home: Account) -> Result<Vec<(Account, Visibility)>, String> {
    let Some(v) = c.value("X-KABOOME-ALSO") else { return Ok(vec![]) };
    let mut out = Vec::new();
    for part in v.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let parsed = part.split_once('=').and_then(|(a, v)| Some((Account::parse(a.trim())?, Visibility::parse(v)?)));
        out.push(parsed.ok_or_else(|| t!("item.also", value = format!("{part:?}")))?);
    }
    out.retain(|(a, _)| *a != home);
    out.sort();
    out.dedup_by_key(|(a, _)| *a);
    Ok(out)
}

/// X-KABOOME-MOVED: `<UTC start>=<YYYYMMDD>`, comma-separated. Merged as a set,
/// so two devices that moved the same occurrence may both leave an entry: the
/// later day wins, the same on every device.
fn moved_list(c: &Component) -> Result<Vec<(Timestamp, Date)>, String> {
    let Some(v) = c.value("X-KABOOME-MOVED") else { return Ok(vec![]) };
    let bad = |part: &str| t!("item.time", name = "X-KABOOME-MOVED", value = format!("{part:?}"));
    let mut out: Vec<(Timestamp, Date)> = Vec::new();
    for part in v.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (start, day) = part.split_once('=').ok_or_else(|| bad(part))?;
        let (start, _) =
            parse_time(&Prop::new("X-KABOOME-MOVED", start.trim()), &TimeZone::UTC).ok_or_else(|| bad(part))?;
        let day = Date::strptime("%Y%m%d", day.trim()).map_err(|_| bad(part))?;
        out.push((start, day));
    }
    out.sort();
    out.reverse();
    out.dedup_by_key(|(s, _)| *s);
    out.reverse();
    Ok(out)
}

fn push_text_opt(c: &mut Component, name: &str, text: &str) {
    if !text.is_empty() {
        c.push_text(name, text);
    }
}

fn transp_prop(t: Transp) -> Prop {
    Prop::new("TRANSP", if t == Transp::Busy { "OPAQUE" } else { "TRANSPARENT" })
}

fn bool_prop(name: &str, v: bool) -> Prop {
    Prop::new(name, if v { "TRUE" } else { "FALSE" })
}

fn bool_value(c: &Component, name: &str, default: bool) -> Result<bool, String> {
    match c.value(name).map(str::to_ascii_uppercase).as_deref() {
        None => Ok(default),
        Some("TRUE") => Ok(true),
        Some("FALSE") => Ok(false),
        Some(v) => Err(t!("item.bool", name = name, value = format!("{v:?}"))),
    }
}

fn account_prop(c: &Component) -> Result<Account, String> {
    match c.value("X-KABOOME-ACCOUNT") {
        Some(a) => Account::parse(a).ok_or_else(|| t!("item.account", value = format!("{a:?}"))),
        None => Ok(Account::PRIVATE),
    }
}

fn req_duration(c: &Component, name: &str) -> Result<SignedDuration, String> {
    opt_duration(c, name)?.ok_or_else(|| format!("{name} is missing"))
}

fn opt_duration(c: &Component, name: &str) -> Result<Option<SignedDuration>, String> {
    c.value(name)
        .map(|v| parse_duration(v).ok_or_else(|| t!("item.duration", name = name, value = format!("{v:?}"))))
        .transpose()
}

fn req_time(c: &Component, name: &str, tz: &TimeZone) -> Result<(Timestamp, bool), String> {
    let p = c.prop(name).ok_or_else(|| format!("{name} is missing"))?;
    parse_time(p, tz).ok_or_else(|| t!("item.time", name = name, value = format!("{:?}", p.value)))
}

fn opt_time(c: &Component, name: &str, tz: &TimeZone) -> Result<Option<Timestamp>, String> {
    match c.prop(name) {
        None => Ok(None),
        Some(p) => parse_time(p, tz)
            .map(|(t, _)| Some(t))
            .ok_or_else(|| t!("item.time", name = name, value = format!("{:?}", p.value))),
    }
}

/// Returns the instant and whether the value was a DATE (all-day).
pub fn parse_time(p: &Prop, default_tz: &TimeZone) -> Option<(Timestamp, bool)> {
    let v = p.value.trim();
    if p.param("VALUE") == Some("DATE") || v.len() == 8 {
        let d = Date::strptime("%Y%m%d", v).ok()?;
        return Some((d.to_zoned_datetime(default_tz.clone()).ok()?.timestamp(), true));
    }
    if let Some(utc) = v.strip_suffix('Z') {
        let dt = DateTime::strptime("%Y%m%dT%H%M%S", utc).ok()?;
        return Some((dt.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp(), false));
    }
    let dt = DateTime::strptime("%Y%m%dT%H%M%S", v).ok()?;
    let tz = match p.param("TZID") {
        Some(id) => TimeZone::get(id).ok()?,
        None => default_tz.clone(),
    };
    Some((dt.to_zoned_datetime(tz).ok()?.timestamp(), false))
}

pub fn fmt_utc(t: Timestamp) -> String {
    t.strftime("%Y%m%dT%H%M%SZ").to_string()
}

fn fmt_date(t: Timestamp, tz: &TimeZone) -> String {
    t.to_zoned_datetime(tz.clone()).strftime("%Y%m%d").to_string()
}

/// RFC 5545 duration subset: `P[nW]` or `P[nD][T[nH][nM][nS]]`, non-negative.
pub fn parse_duration(s: &str) -> Option<SignedDuration> {
    let s = s.trim().strip_prefix('P')?;
    let mut secs: i64 = 0;
    let mut num = String::new();
    let mut in_time = false;
    let mut any = false;
    for ch in s.chars() {
        match ch {
            '0'..='9' => num.push(ch),
            'T' if !in_time && num.is_empty() => in_time = true,
            'W' | 'D' | 'H' | 'M' | 'S' => {
                let n: i64 = num.parse().ok()?;
                num.clear();
                let unit = match (ch, in_time) {
                    ('W', false) => 7 * 86400,
                    ('D', false) => 86400,
                    ('H', true) => 3600,
                    ('M', true) => 60,
                    ('S', true) => 1,
                    _ => return None,
                };
                secs = secs.checked_add(n.checked_mul(unit)?)?;
                any = true;
            }
            _ => return None,
        }
    }
    (any && num.is_empty()).then(|| SignedDuration::from_secs(secs))
}

pub fn fmt_duration(d: SignedDuration) -> String {
    let total = d.as_secs().max(0);
    if total == 0 {
        return "PT0S".into();
    }
    let (h, m, s) = (total / 3600, total % 3600 / 60, total % 60);
    let mut out = String::from("PT");
    if h > 0 {
        out.push_str(&format!("{h}H"));
    }
    if m > 0 {
        out.push_str(&format!("{m}M"));
    }
    if s > 0 {
        out.push_str(&format!("{s}S"));
    }
    out
}

/// Longest UID used as the file name as is: even the temporary `.<name>.ics.tmp`
/// written first fits the 255 bytes file systems allow per name. Google event IDs
/// reach 1024 characters.
pub const MAX_STEM: usize = 240;

/// File name (without `.ics`) for a UID: the UID itself, or, if too long, its start
/// plus `~` and a hash of the whole UID. `~` never occurs in a UID, so the two
/// forms cannot collide.
pub fn file_stem(uid: &str) -> std::borrow::Cow<'_, str> {
    if uid.len() <= MAX_STEM {
        return uid.into();
    }
    let hash = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, uid.as_bytes());
    let tag = data_encoding::HEXLOWER.encode(&hash.as_ref()[..16]);
    // UIDs are ASCII (checked when read), so any byte index is a char boundary.
    let keep = uid.char_indices().nth(MAX_STEM - tag.len() - 1).map_or(uid.len(), |(i, _)| i);
    format!("{}~{tag}", &uid[..keep]).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_uids_get_a_short_unique_file_name() {
        let tz = berlin();
        let uid = format!("privat-{}", "e9im6r31".repeat(31));
        let text = format!(
            "BEGIN:VEVENT\nUID:{uid}\nSUMMARY:Daily\nDTSTART:20261102T090000Z\nDTEND:20261102T091500Z\nEND:VEVENT\n"
        );
        let item = Item::from_ics(&text, &format!("calendars/privat/{}.ics", file_stem(&uid)), &tz).unwrap();
        assert_eq!(item.uid(), uid);
        let name = item.rel_path().rsplit('/').next().unwrap().to_owned();
        assert!(name.len() <= MAX_STEM + 4, "{name}");
        assert!(name.contains('~'));
        assert_ne!(file_stem(&uid), file_stem(&format!("{uid}x")));
        assert_eq!(file_stem("kurz"), "kurz");
        // The old full-length path (snapshots, records from before) is still read.
        assert!(Item::from_ics(&text, &format!("calendars/privat/{uid}.ics"), &tz).is_ok());
        assert!(Item::from_ics(&text, "calendars/beruflich/x.ics", &tz).is_err());
    }

    fn berlin() -> TimeZone {
        TimeZone::get("Europe/Berlin").unwrap()
    }

    fn task() -> Task {
        Task {
            uid: "t1".into(),
            account: Account::WORK,
            summary: "Report, part 1".into(),
            description: "Line 1\nLine 2".into(),
            priority: 2,
            duration: SignedDuration::from_mins(150),
            day: None,
            block: None,
            category: String::new(),
            by: None,
            earliest: None,
            due: Some("2026-11-06T16:00:00Z".parse().unwrap()),
            done: false,
            encrypt: true,
            rrule: None,
            goal: None,
            done_at: vec![],
            moved: vec![],
            ticks: vec![],
        }
    }

    #[test]
    fn task_roundtrip() {
        let item = Item::Task(task());
        let text = item.to_ics(&berlin());
        assert_eq!(Item::from_ics(&text, "tasks/t1.ics", &berlin()).unwrap(), item);
    }

    #[test]
    fn event_account_comes_from_folder() {
        let text = "BEGIN:VEVENT\nUID:e1\nSUMMARY:Doctor\nDTSTART;TZID=Europe/Berlin:20261102T090000\nDTEND:20261102T090000Z\nEND:VEVENT\n";
        let Item::Event(e) = Item::from_ics(text, "calendars/privat/e1.ics", &berlin()).unwrap() else {
            panic!("not an event")
        };
        assert_eq!(e.account, Account::PRIVATE);
        assert_eq!(e.start, "2026-11-02T08:00:00Z".parse().unwrap());
        assert!(e.encrypt, "local events are encrypted by default");
        assert!(Item::from_ics(text, "calendars/a_b/e1.ics", &berlin()).is_err());
        let Item::Event(e) = Item::from_ics(text, "calendars/acme/e1.ics", &berlin()).unwrap() else { panic!() };
        assert_eq!(e.account.as_str(), "acme");
        assert!(Item::from_ics(text, "calendars/privat/other.ics", &berlin()).is_err());
    }

    #[test]
    fn zero_length_events_from_google_are_read_but_reversed_ones_are_not() {
        let at = |end: &str| {
            format!("BEGIN:VEVENT\nUID:e1\nSUMMARY:Reminder\nDTSTART:20261102T090000Z\nDTEND:{end}\nEND:VEVENT\n")
        };
        assert!(Item::from_ics(&at("20261102T090000Z"), "calendars/privat/e1.ics", &berlin()).is_ok());
        assert!(Item::from_ics(&at("20261102T085900Z"), "calendars/privat/e1.ics", &berlin()).is_err());
    }

    #[test]
    fn further_calendars_are_read_in_canonical_form() {
        let tz = TimeZone::UTC;
        let ics = |also: &str| {
            format!(
                "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:e1\r\nSUMMARY:Lunch\r\nDTSTART:20261102T120000Z\r\n\
                 DTEND:20261102T130000Z\r\nX-KABOOME-ALSO:{also}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
            )
        };
        let Item::Event(e) =
            Item::from_ics(&ics("work=details, acme=BUSY,private=DETAILS"), "calendars/private/e1.ics", &tz).unwrap()
        else {
            panic!()
        };
        let acme = Account::new("acme").unwrap();
        assert_eq!(e.also, vec![(acme, Visibility::Busy), (Account::WORK, Visibility::Details)], "home left out");
        assert_eq!(e.plaintext_targets(), vec![Account::WORK]);
        assert!(Item::Event(e.clone()).to_ics(&tz).contains("X-KABOOME-ALSO:acme=BUSY,work=DETAILS"));
        // Both choices for one calendar (e.g. after a merge): the more private one wins.
        let Item::Event(both) =
            Item::from_ics(&ics("work=DETAILS,work=BUSY"), "calendars/private/e1.ics", &tz).unwrap()
        else {
            panic!()
        };
        assert_eq!(both.also, vec![(Account::WORK, Visibility::Busy)]);
        assert!(Item::from_ics(&ics("work=LOUD"), "calendars/private/e1.ics", &tz).is_err());
        assert!(Item::from_ics(&ics("Not An Id=BUSY"), "calendars/private/e1.ics", &tz).is_err());
    }

    #[test]
    fn google_details_survive_the_folder() {
        let tz = TimeZone::get("Europe/Berlin").unwrap();
        let e = Item::Event(Event {
            uid: "beruflich-abc12345".into(),
            account: Account::WORK,
            origin: Origin::Google,
            summary: "Team sync".into(),
            location: "Room 4.12".into(),
            description: "Agenda: Budget".into(),
            start: "2026-11-04T09:00:00Z".parse().unwrap(),
            end: "2026-11-04T10:00:00Z".parse().unwrap(),
            all_day: false,
            rrule: None,
            exdates: vec![],
            transp: Transp::Busy,
            encrypt: false,
            organizer: Some("mailto:boss@company.example".into()),
            attendees: vec![
                Attendee {
                    address: "mailto:jane@company.example".into(),
                    name: "Doe, Jane: Team A".into(),
                    status: "ACCEPTED".into(),
                    resource: false,
                    optional: true,
                    tag: String::new(),
                },
                Attendee {
                    address: "mailto:room412@resource.calendar.google.com".into(),
                    name: "Room 4.12".into(),
                    status: "ACCEPTED".into(),
                    resource: true,
                    optional: false,
                    tag: String::new(),
                },
            ],
            conference: Some("https://meet.google.com/abc-defg-hij".into()),
            dial_in: crate::meeting::Details { id: Some("abc-defg-hij".into()), phones: vec!["+49 30 123,,123#".into()] },
            link: Some("https://www.google.com/calendar/event?eid=xyz".into()),
            editable: false,
            invited: true,
            ticks: vec![],
            done: vec![],
            also: vec![],
            released: vec![],
            invite: crate::model::Invite::Private,
            host: None,
            fixed: false,
        });
        let text = e.to_ics(&tz);
        assert_eq!(Item::from_ics(&text, &e.rel_path(), &tz).unwrap(), e, "{text}");
    }

    #[test]
    fn all_day_dates_stay_on_their_day() {
        let text = "BEGIN:VEVENT\nUID:u\nSUMMARY:Vacation\nDTSTART;VALUE=DATE:20261102\nDTEND;VALUE=DATE:20261103\nEND:VEVENT\n";
        let item = Item::from_ics(text, "calendars/privat/u.ics", &berlin()).unwrap();
        let out = item.to_ics(&berlin());
        assert!(out.contains("DTSTART;VALUE=DATE:20261102"), "{out}");
        assert_eq!(Item::from_ics(&out, "calendars/privat/u.ics", &berlin()).unwrap(), item);
    }

    fn daily(all_day: bool) -> Event {
        let tz = berlin();
        let at = |d: i8, h: i8| {
            jiff::civil::date(2026, 11, d).at(h, 0, 0, 0).to_zoned_datetime(tz.clone()).unwrap().timestamp()
        };
        let (start, end) = if all_day { (at(2, 0), at(3, 0)) } else { (at(2, 7), at(2, 8)) };
        Event {
            uid: "sport".into(),
            account: Account::PRIVATE,
            origin: Origin::Local,
            summary: "Running".into(),
            location: String::new(),
            description: String::new(),
            start,
            end,
            all_day,
            rrule: Some("FREQ=DAILY;COUNT=5".into()),
            exdates: vec![],
            transp: Transp::Busy,
            encrypt: true,
            organizer: None,
            attendees: vec![],
            conference: None,
            dial_in: Default::default(),
            link: None,
            editable: true,
            invited: false,
            ticks: vec![],
            done: vec![],
            also: vec![],
            released: vec![],
            invite: crate::model::Invite::Private,
            host: None,
            fixed: false,
        }
    }

    #[test]
    fn one_occurrence_can_leave_its_series() {
        let tz = berlin();
        for all_day in [false, true] {
            let mut series = daily(all_day);
            let (from, to) = (series.start, series.start + SignedDuration::from_hours(24 * 10));
            let third = series.occurrences(&tz, from, to)[2].0;
            series.set_done_at(third, true);
            let one = series.detach(third, "sport-1".into());

            assert_eq!((one.start, one.rrule.as_deref(), one.done.as_slice()), (third, None, [third].as_slice()));
            assert_eq!(one.end.duration_since(one.start), series.end.duration_since(series.start));
            let left = series.occurrences(&tz, from, to);
            assert_eq!(left.len(), 4, "COUNT includes the skipped one (RFC 5545)");
            assert!(!left.iter().any(|(s, _)| *s == third));
            assert!(!series.is_done_at(third));

            let item = Item::Event(series);
            let text = item.to_ics(&tz);
            assert!(text.contains("EXDATE"), "{text}");
            assert_eq!(Item::from_ics(&text, &item.rel_path(), &tz).unwrap(), item, "{text}");
        }
        // EXDATE from other programs: several properties, local time with TZID.
        let text = "BEGIN:VEVENT\nUID:s\nSUMMARY:x\nDTSTART:20261102T060000Z\nDTEND:20261102T070000Z\nRRULE:FREQ=DAILY\nEXDATE;TZID=Europe/Berlin:20261103T070000,20261104T070000\nEXDATE:20261106T060000Z\nEND:VEVENT\n";
        let Item::Event(e) = Item::from_ics(text, "calendars/private/s.ics", &tz).unwrap() else { panic!() };
        assert_eq!(e.exdates.len(), 3);
        assert_eq!(e.exdates[0], "2026-11-03T06:00:00Z".parse().unwrap());
    }

    #[test]
    fn shifting_a_series_takes_its_marks_along() {
        let mut e = daily(false);
        let first = e.start;
        e.exclude(first + SignedDuration::from_hours(24));
        e.set_done_at(first, true);
        e.shift(SignedDuration::from_mins(30));
        assert_eq!(e.start, first + SignedDuration::from_mins(30));
        assert!(e.is_done_at(e.start));
        assert_eq!(e.exdates, vec![first + SignedDuration::from_mins(24 * 60 + 30)]);
    }

    #[test]
    fn an_occurrence_moves_to_another_day() {
        let tz = berlin();
        let day = |d: i8, h: i8| {
            jiff::civil::date(2026, 12, d).at(h, 0, 0, 0).to_zoned_datetime(tz.clone()).unwrap().timestamp()
        };
        let mut t = Task {
            uid: "walk".into(),
            earliest: Some(day(2, 7)),
            due: Some(day(2, 21)),
            rrule: Some("FREQ=WEEKLY".into()),
            ..task()
        };
        // This week's walk (Wednesday 2nd) moves to Friday the 4th.
        t.set_moved(day(2, 7), Some(jiff::civil::date(2026, 12, 4)), &tz);
        assert_eq!(t.moved_to(day(2, 7)), Some(jiff::civil::date(2026, 12, 4)));
        assert_eq!(t.occurrence_window(day(2, 7), &tz), (day(4, 7), day(4, 21)));
        assert_eq!(t.planned_windows(&tz, day(4, 0), day(5, 0)), vec![(day(2, 7), day(4, 7), day(4, 21))]);
        assert!(t.planned_windows(&tz, day(2, 0), day(3, 0)).is_empty());
        let item = Item::Task(t.clone());
        let text = item.to_ics(&tz);
        assert!(text.contains("X-KABOOME-MOVED:20261202T060000Z=20261204"), "{text}");
        assert_eq!(Item::from_ics(&text, "tasks/walk.ics", &tz).unwrap(), item);
        // Back to its own day: no entry left.
        t.set_moved(day(2, 7), Some(jiff::civil::date(2026, 12, 2)), &tz);
        assert!(t.moved.is_empty());
    }

    #[test]
    fn recurring_tasks_roundtrip_and_split_into_occurrences() {
        let tz = berlin();
        let day = |d: i8, h: i8| {
            jiff::civil::date(2026, 12, d).at(h, 0, 0, 0).to_zoned_datetime(tz.clone()).unwrap().timestamp()
        };
        let mut t = Task {
            uid: "health".into(),
            description: "- [0/8] Water ⏰3@+30m ⏰90m\n- [ ] Meditate ⏰18:00".into(),
            earliest: Some(day(2, 7)),
            due: Some(day(2, 21)),
            rrule: Some("FREQ=DAILY".into()),
            ..task()
        };
        t.set_done_at(day(3, 7), true);
        t.ticks = vec![Tick {
            at: day(2, 8),
            occurrence: Some(day(2, 7)),
            key: crate::checklist::parse(&t.description).unwrap()[0].key.clone(),
            op: crate::checklist::Op::Add(1),
        }];
        let item = Item::Task(t.clone());
        let text = item.to_ics(&tz);
        assert_eq!(Item::from_ics(&text, "tasks/health.ics", &tz).unwrap(), item, "{text}");

        let w = t.windows(&tz, day(2, 0), day(5, 0));
        assert_eq!(w, vec![(day(2, 7), day(2, 21)), (day(3, 7), day(3, 21)), (day(4, 7), day(4, 21))]);
        let occ = t.occurrence(day(3, 7));
        assert!(occ.done);
        assert_eq!((occ.earliest, occ.due, occ.rrule.as_deref()), (Some(day(3, 7)), Some(day(3, 21)), None));
        assert_eq!(split_occurrence(&occ.uid), Some(("health", day(3, 7))));
        assert_eq!(split_occurrence("health"), None);

        // A rule needs a window; a time of day needs a recurring task.
        let no_window = text.replace(&format!("DTSTART:{}\r\n", fmt_utc(day(2, 7))), "");
        assert!(Item::from_ics(&no_window, "tasks/health.ics", &tz).is_err());
        let plain = Item::Task(Task { rrule: None, done_at: vec![], ticks: vec![], ..t }).to_ics(&tz);
        assert!(Item::from_ics(&plain, "tasks/health.ics", &tz).is_err());
    }

    #[test]
    fn invalid_tasks_are_rejected() {
        let base = Item::Task(task()).to_ics(&berlin());
        for (from, to) in [
            ("X-KABOOME-DURATION:PT2H30M", "X-KABOOME-DURATION:two hours"),
            ("PRIORITY:2", "PRIORITY:12"),
            ("X-KABOOME-ENCRYPT:TRUE", "X-KABOOME-ENCRYPT:maybe"),
            ("UID:t1", "UID:../../etc"),
        ] {
            assert!(base.contains(from), "{from}");
            let broken = base.replace(from, to);
            assert!(Item::from_ics(&broken, "tasks/t1.ics", &berlin()).is_err(), "{to}");
        }
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("PT1H30M"), Some(SignedDuration::from_mins(90)));
        assert_eq!(parse_duration("P1W"), Some(SignedDuration::from_hours(168)));
        assert_eq!(parse_duration("P1DT2H"), Some(SignedDuration::from_hours(26)));
        assert_eq!(parse_duration("PT"), None);
        assert_eq!(parse_duration("P1H"), None);
        assert_eq!(fmt_duration(SignedDuration::from_mins(90)), "PT1H30M");
    }

    #[test]
    fn focus_hours_are_written_and_read_back() {
        let r = Rule::decode("focushours=mo, FR/9:00-17:30").unwrap();
        assert_eq!(r.encode(), "focushours=MO,FR/09:00-17:30");
        assert_eq!(Rule::decode(&r.encode()), Some(r));
        assert!(Rule::decode("focushours=SU/00:00-24:00").is_some());
        for bad in [
            "/09:00-17:00",
            "XX/09:00-17:00",
            "MO/09:00-09:00",
            "MO/24:00-06:00",
            "MO/09:00-24:01",
            "MO/09:60-10:00",
            "MO",
        ] {
            assert_eq!(Rule::decode(&format!("focushours={bad}")), None, "{bad}");
        }
    }

    #[test]
    fn focus_hours_may_cross_midnight() {
        let r = Rule::decode("focushours=MO,SU/22:00-6:00").unwrap();
        assert_eq!(r.encode(), "focushours=MO,SU/22:00-06:00");
        assert!(matches!(r, Rule::FocusHours(h) if h.over_midnight()));
        // Until midnight does not cross it, and stays readable for older versions.
        let r = Rule::decode("focushours=MO/22:00-00:00").unwrap();
        assert_eq!(r.encode(), "focushours=MO/22:00-24:00");
    }
}
