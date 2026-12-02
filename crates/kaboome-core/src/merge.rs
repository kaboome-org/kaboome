//! Three-way merge of two concurrent versions of an item, property by property.

use std::collections::{BTreeMap, BTreeSet};

use jiff::tz::TimeZone;

use crate::ics::{self, Component, Prop};
use crate::model::Item;

/// Merges `local` and `remote` against their common `base`. A property changed on
/// one side only takes that side; changed on both, the newer clock wins. Without a
/// base, or if the field mix is not a valid item, the newer version wins as a whole.
pub fn merge(base: Option<&Item>, local: (&Item, &str), remote: (&Item, &str), tz: &TimeZone) -> Item {
    let local_newer = local.1 >= remote.1;
    let winner = if local_newer { local.0 } else { remote.0 };
    let Some(base) = base else { return winner.clone() };

    let (b, l, r) = (props(base, tz), props(local.0, tz), props(remote.0, tz));
    let names: BTreeSet<&String> = b.keys().chain(l.keys()).chain(r.keys()).collect();
    let mut comp = Component::new(&inner(winner, tz).name);
    for name in names {
        let pick = three_way(b.get(name), l.get(name), r.get(name), local_newer);
        comp.props.extend(pick.into_iter().flatten().cloned());
    }
    let path = three_way(Some(&base.rel_path()), Some(&local.0.rel_path()), Some(&remote.0.rel_path()), local_newer)
        .cloned()
        .unwrap_or_else(|| winner.rel_path());

    let mut cal = Component::new("VCALENDAR");
    cal.children.push(comp);
    Item::from_ics(&ics::write(&cal), &path, tz).unwrap_or_else(|_| winner.clone())
}

fn three_way<'a, T: PartialEq>(
    b: Option<&'a T>,
    l: Option<&'a T>,
    r: Option<&'a T>,
    local_newer: bool,
) -> Option<&'a T> {
    if l == r || r == b {
        l
    } else if l == b {
        r
    } else if local_newer {
        l
    } else {
        r
    }
}

fn inner(item: &Item, tz: &TimeZone) -> Component {
    let root = ics::parse(&item.to_ics(tz)).expect("canonical ICS is parsable");
    root.children.into_iter().next().expect("one entry per item")
}

/// Properties grouped by name (repeated ones like ATTENDEE stay together).
fn props(item: &Item, tz: &TimeZone) -> BTreeMap<String, Vec<Prop>> {
    let mut out: BTreeMap<String, Vec<Prop>> = BTreeMap::new();
    for p in inner(item, tz).props {
        out.entry(p.name.clone()).or_default().push(p);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Account, Task};
    use jiff::SignedDuration;

    fn task() -> Task {
        Task {
            uid: "t".into(),
            account: Account::PRIVATE,
            summary: "Taxes".into(),
            description: String::new(),
            priority: 3,
            duration: SignedDuration::from_hours(2),
            min_chunk: SignedDuration::from_mins(30),
            max_chunk: SignedDuration::from_hours(2),
            earliest: None,
            due: None,
            done: false,
            encrypt: true,
        }
    }

    #[test]
    fn edits_to_different_fields_both_survive() {
        let tz = TimeZone::UTC;
        let base = Item::Task(task());
        let local = Item::Task(Task { priority: 1, ..task() });
        let remote = Item::Task(Task { duration: SignedDuration::from_hours(4), ..task() });
        let merged = merge(Some(&base), (&local, "1"), (&remote, "2"), &tz);
        let Item::Task(m) = merged else { panic!() };
        assert_eq!((m.priority, m.duration), (1, SignedDuration::from_hours(4)));
    }

    #[test]
    fn same_field_newer_clock_wins() {
        let tz = TimeZone::UTC;
        let base = Item::Task(task());
        let local = Item::Task(Task { summary: "local".into(), ..task() });
        let remote = Item::Task(Task { summary: "remote".into(), ..task() });
        assert_eq!(merge(Some(&base), (&local, "2"), (&remote, "1"), &tz).summary(), "local");
        assert_eq!(merge(Some(&base), (&local, "1"), (&remote, "2"), &tz).summary(), "remote");
    }
}
