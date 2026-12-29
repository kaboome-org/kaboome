//! People to invite: one ranked list of suggestions for the event editor.
//!
//! Sources, best first:
//! 1. **Calendar**: attendees and organizers of the events Kaboome already knows
//!    (no extra permission).
//! 2. **Group**: members of the user's groups. They can get an encrypted
//!    invitation (`kaboome`).
//! 3. **Contacts**: the provider's address book, only if the user turned it on
//!    for that account (Google People API, Microsoft Graph People). Cached in the
//!    vault (`state.db`, table `contacts`), never written to any calendar.
//! 4. **Connected**: whose calendar is connected here (a partner's, one shared with
//!    the user). An event can be written straight into it.
//! 5. **Typed**: an address the user types that no source knows.
//!
//! Nothing here leaves the device.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::model::{Item, Origin};

/// An address book entry from a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contact {
    /// Lower case, without `mailto:`.
    pub email: String,
    pub name: String,
}

/// Where a suggestion comes from, in the order they are ranked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Calendar,
    Group,
    Contacts,
    Connected,
    Typed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    /// Lower case, without `mailto:`.
    pub email: String,
    pub name: String,
    pub source: Source,
    /// Shares a group with the user: can get an encrypted invitation.
    pub kaboome: bool,
    /// How often the person shows up in the calendar (ranking within a source).
    #[serde(skip)]
    pub seen: u32,
    /// The user's groups this person is a member of (account ids).
    #[serde(default)]
    pub groups: Vec<String>,
}

/// `mailto:Jane@X.org` → `jane@x.org`; `None` if it is no plausible address.
pub fn normalize_email(s: &str) -> Option<String> {
    let s = s.trim();
    let s = s.strip_prefix("mailto:").or_else(|| s.strip_prefix("MAILTO:")).unwrap_or(s).trim().to_lowercase();
    let (local, domain) = s.split_once('@')?;
    let ok = !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !s.chars().any(|c| c.is_whitespace() || c.is_control() || "<>,;:\"()[]\\".contains(c))
        && !domain.contains('@')
        && s.len() <= 254;
    ok.then_some(s)
}

/// Rooms and other resources Google lists as attendees are no people to invite.
fn is_resource(email: &str) -> bool {
    email.ends_with("@resource.calendar.google.com") || email.ends_with("@group.calendar.google.com")
}

/// Attendees and organizers of the known events, with how often each occurs.
/// The user's own addresses (`own`, lower case) are left out.
pub fn from_calendar<'a>(items: impl IntoIterator<Item = &'a Item>, own: &[String]) -> Vec<Person> {
    let mut by: BTreeMap<String, Person> = BTreeMap::new();
    let mut add = |address: &str, name: &str| {
        let Some(email) = normalize_email(address) else { return };
        if own.contains(&email) || is_resource(&email) {
            return;
        }
        let p = by.entry(email.clone()).or_insert_with(|| Person {
            email,
            name: String::new(),
            source: Source::Calendar,
            kaboome: false,
            seen: 0,
            groups: vec![],
        });
        p.seen += 1;
        if p.name.is_empty() && !name.trim().is_empty() {
            p.name = name.trim().to_owned();
        }
    };
    for item in items {
        let Item::Event(e) = item else { continue };
        for a in e.attendees.iter().filter(|a| !a.resource) {
            add(&a.address, &a.name);
        }
        if e.origin == Origin::Google
            && let Some(o) = &e.organizer
        {
            add(o, "");
        }
    }
    by.into_values().collect()
}

/// Suggestions for `query` (name or address, any case), at most `limit`, best
/// first. A person known from several sources appears once, at the best rank,
/// with the best name, marked `kaboome` if any group knows them. A typed address
/// nobody knows comes last.
pub fn suggest(query: &str, sources: &[Vec<Person>], own: &[String], limit: usize) -> Vec<Person> {
    let q = query.trim().to_lowercase();
    let mut by: BTreeMap<String, Person> = BTreeMap::new();
    for p in sources.iter().flatten() {
        if own.contains(&p.email) {
            continue;
        }
        match by.get_mut(&p.email) {
            Some(seen) => {
                seen.kaboome |= p.kaboome;
                for g in &p.groups {
                    if !seen.groups.contains(g) {
                        seen.groups.push(g.clone());
                    }
                }
                if seen.name.is_empty() {
                    seen.name.clone_from(&p.name);
                }
                if p.source < seen.source {
                    (seen.source, seen.seen) = (p.source, p.seen);
                }
            }
            None => {
                by.insert(p.email.clone(), p.clone());
            }
        }
    }
    let quality = |p: &Person| -> Option<u8> {
        if q.is_empty() {
            return Some(2);
        }
        let name = p.name.to_lowercase();
        if p.email.starts_with(&q) || name.starts_with(&q) || name.split_whitespace().any(|w| w.starts_with(&q)) {
            Some(0)
        } else if p.email.contains(&q) || name.contains(&q) {
            Some(1)
        } else {
            None
        }
    };
    let mut hits: Vec<(u8, Person)> = by.into_values().filter_map(|p| quality(&p).map(|m| (m, p))).collect();
    hits.sort_by(|(ma, a), (mb, b)| {
        (a.source, *ma, std::cmp::Reverse(a.seen), &a.name, &a.email).cmp(&(
            b.source,
            *mb,
            std::cmp::Reverse(b.seen),
            &b.name,
            &b.email,
        ))
    });
    let mut out: Vec<Person> = hits.into_iter().map(|(_, p)| p).take(limit).collect();
    if let Some(email) = normalize_email(&q)
        && !out.iter().any(|p| p.email == email)
        && !own.contains(&email)
    {
        out.truncate(limit.saturating_sub(1));
        out.push(Person { email, name: String::new(), source: Source::Typed, kaboome: false, seen: 0, groups: vec![] });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Account, Attendee, Event, Transp};

    fn event(origin: Origin, organizer: Option<&str>, attendees: &[(&str, &str)]) -> Item {
        let t: jiff::Timestamp = "2026-11-02T10:00:00Z".parse().unwrap();
        Item::Event(Event {
            uid: "e".into(),
            account: Account::PRIVATE,
            origin,
            summary: "x".into(),
            location: String::new(),
            description: String::new(),
            start: t,
            end: t,
            all_day: false,
            rrule: None,
            exdates: vec![],
            transp: Transp::Busy,
            encrypt: true,
            organizer: organizer.map(str::to_owned),
            attendees: attendees
                .iter()
                .map(|(a, n)| Attendee { address: (*a).into(), name: (*n).into(), ..Default::default() })
                .collect(),
            conference: None,
            dial_in: Default::default(),
            link: None,
            editable: true,
            invited: false,
            done: vec![],
            ticks: vec![],
            also: vec![],
            invite: crate::model::Invite::Private,
            host: None,
            fixed: false,
        })
    }

    #[test]
    fn addresses_are_normalized_and_checked() {
        assert_eq!(normalize_email("mailto:Jane.Doe@Example.ORG").as_deref(), Some("jane.doe@example.org"));
        assert_eq!(normalize_email(" kim@x.de ").as_deref(), Some("kim@x.de"));
        for bad in ["", "kim", "kim@", "@x.de", "kim@x", "kim@.de", "a b@x.de", "<kim@x.de>", "kim@x.de,lou@y.de"] {
            assert_eq!(normalize_email(bad), None, "{bad}");
        }
    }

    #[test]
    fn calendar_people_are_counted_without_the_user_and_rooms() {
        let own = vec!["me@x.de".to_owned()];
        let items = [
            event(
                Origin::Google,
                Some("mailto:Boss@Company.example"),
                &[
                    ("mailto:me@x.de", "Me"),
                    ("mailto:jane@company.example", "Jane Doe"),
                    ("mailto:room@resource.calendar.google.com", "Room"),
                ],
            ),
            event(Origin::Local, Some("mailto:ignored-local-organizer@x.de"), &[("mailto:jane@company.example", "")]),
        ];
        let people = from_calendar(&items, &own);
        let emails: Vec<(&str, u32)> = people.iter().map(|p| (p.email.as_str(), p.seen)).collect();
        assert_eq!(emails, vec![("boss@company.example", 1), ("jane@company.example", 2)]);
        assert_eq!(people[1].name, "Jane Doe");
    }

    #[test]
    fn suggestions_rank_by_source_then_match_and_merge_duplicates() {
        let p = |email: &str, name: &str, source: Source, kaboome: bool, seen: u32| Person {
            email: email.into(),
            name: name.into(),
            source,
            kaboome,
            seen,
            groups: if kaboome { vec!["family".into()] } else { vec![] },
        };
        let calendar = vec![
            p("kim@work.example", "", Source::Calendar, false, 3),
            p("ann@x.de", "Ann", Source::Calendar, false, 9),
        ];
        let groups = vec![
            p("kim@work.example", "Kim Lee", Source::Group, true, 0),
            p("kira@home.de", "Kira", Source::Group, true, 0),
        ];
        let contacts = vec![
            p("kilian@y.de", "Kilian", Source::Contacts, false, 0),
            p("me@x.de", "Me", Source::Contacts, false, 0),
        ];
        let own = vec!["me@x.de".to_owned()];
        let got = suggest("ki", &[calendar, groups, contacts], &own, 10);
        let summary: Vec<(&str, &str, Source, bool)> =
            got.iter().map(|p| (p.email.as_str(), p.name.as_str(), p.source, p.kaboome)).collect();
        assert_eq!(
            summary,
            vec![
                ("kim@work.example", "Kim Lee", Source::Calendar, true),
                ("kira@home.de", "Kira", Source::Group, true),
                ("kilian@y.de", "Kilian", Source::Contacts, false),
            ]
        );
        let typed = suggest("New.Person@Z.org", &[], &own, 5);
        assert_eq!(typed.len(), 1);
        assert_eq!((typed[0].email.as_str(), typed[0].source), ("new.person@z.org", Source::Typed));
        assert!(suggest("me@x.de", &[], &own, 5).is_empty(), "not the user");
    }
}
