//! Three-way merge of two concurrent versions of an item, property by property.

use std::collections::{BTreeMap, BTreeSet};

use jiff::tz::TimeZone;

use crate::ics::{self, Component, Prop};
use crate::model::Item;

/// Merges `local` and `remote` against their common `base`. A property changed on
/// one side only takes that side; changed on both, the newer clock wins. Without a
/// base, or if the field mix is not a valid item, the newer version wins as a whole.
pub fn merge(base: Option<&Item>, local: (&Item, &str), remote: (&Item, &str), tz: &TimeZone) -> Item {
    merge_sharing(base, &[], local, remote, tz)
}

/// The same if both sides contain more versions than `base`, none of which contains the others.
/// What one side has as in any of them, it has not changed.
pub fn merge_sharing(
    base: Option<&Item>,
    shared: &[Item],
    local: (&Item, &str),
    remote: (&Item, &str),
    tz: &TimeZone,
) -> Item {
    let local_newer = local.1 >= remote.1;
    let winner = if local_newer { local.0 } else { remote.0 };
    let Some(base) = base else { return winner.clone() };

    let (b, l, r) = (props(base, tz), props(local.0, tz), props(remote.0, tz));
    let shared_props: Vec<_> = shared.iter().map(|i| props(i, tz)).collect();
    let names: BTreeSet<&String> = b.keys().chain(l.keys()).chain(r.keys()).collect();
    let mut comp = Component::new(&inner(winner, tz).name);
    for name in names {
        if SET_PROPS.contains(&name.as_str()) {
            let all: Vec<Prop> =
                shared_props.iter().chain([&b]).filter_map(|p| p.get(name)).flatten().cloned().collect();
            comp.props.extend(merge_set(name, Some(&all), l.get(name), r.get(name)));
            continue;
        }
        let (l, r) = (l.get(name), r.get(name));
        // Both sides contain an encrypted and an open version, and nobody can tell which one was
        // meant last: nothing opens by a guess.
        let known = |v: &Option<&Vec<Prop>>| b.get(name) == *v || shared_props.iter().any(|p| p.get(name) == *v);
        if name == "X-KABOOME-ENCRYPT" && !shared.is_empty() && l != r && known(&l) && known(&r) {
            comp.props.push(Prop::new(name, "TRUE"));
            continue;
        }
        let pick = three_way(base_of(b.get(name), shared_props.iter().map(|p| p.get(name)), l, r), l, r, local_newer);
        comp.props.extend(pick.into_iter().flatten().cloned());
    }
    let (b, l, r) = (base.rel_path(), local.0.rel_path(), remote.0.rel_path());
    let shared_paths: Vec<_> = shared.iter().map(Item::rel_path).collect();
    let b = base_of(Some(&b), shared_paths.iter().map(Some), Some(&l), Some(&r));
    let path = three_way(b, Some(&l), Some(&r), local_newer).cloned().unwrap_or_else(|| winner.rel_path());

    let mut cal = Component::new("VCALENDAR");
    cal.children.push(comp);
    Item::from_ics(&ics::write(&cal), &path, tz).unwrap_or_else(|_| winner.clone())
}

/// Comma-separated lists that are sets: what one side added stays, what one
/// side removed goes. Checked-off occurrences and the checklist log, so a
/// check mark from each of two devices both survive.
const SET_PROPS: &[&str] = &["X-KABOOME-DONE", "X-KABOOME-TICKS", "X-KABOOME-MOVED", "X-KABOOME-ALSO", "X-KABOOME-RELEASED"];

fn merge_set(name: &str, b: Option<&Vec<Prop>>, l: Option<&Vec<Prop>>, r: Option<&Vec<Prop>>) -> Option<Prop> {
    let set = |v: Option<&Vec<Prop>>| -> BTreeSet<String> {
        v.into_iter()
            .flatten()
            .flat_map(|p| p.value.split(',').map(|x| x.trim().to_owned()).collect::<Vec<_>>())
            .filter(|x| !x.is_empty())
            .collect()
    };
    let (b, l, r) = (set(b), set(l), set(r));
    let merged: Vec<String> =
        l.union(&r).filter(|x| !(b.contains(*x) && (!l.contains(*x) || !r.contains(*x)))).cloned().collect();
    (!merged.is_empty()).then(|| Prop::new(name, merged.join(",")))
}

/// The value to compare with: that of a shared version if exactly one side still has it.
fn base_of<'a, T: PartialEq>(
    base: Option<&'a T>,
    shared: impl Iterator<Item = Option<&'a T>>,
    l: Option<&'a T>,
    r: Option<&'a T>,
) -> Option<&'a T> {
    let (mut as_l, mut as_r) = (base == l, base == r);
    for v in shared {
        (as_l, as_r) = (as_l || v == l, as_r || v == r);
    }
    match (as_l, as_r) {
        (true, false) => l,
        (false, true) => r,
        _ => base,
    }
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
            day: None,
            block: None,
            category: String::new(),
            by: None,
            earliest: None,
            due: None,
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
    fn edits_to_different_fields_both_survive() {
        let tz = TimeZone::UTC;
        let base = Item::Task(task());
        let local = Item::Task(Task { priority: 1, ..task() });
        let remote = Item::Task(Task { duration: SignedDuration::from_hours(4), ..task() });
        let merged = merge(Some(&base), (&local, "1"), (&remote, "2"), &tz);
        let Item::Task(m) = merged else { panic!() };
        assert_eq!((m.priority, m.duration), (1, SignedDuration::from_hours(4)));
    }

    /// The goal has nothing to count then; the other changes must not go with it.
    #[test]
    fn a_goal_for_a_task_that_no_longer_repeats_costs_no_other_change() {
        let tz = TimeZone::UTC;
        let habit = Task {
            earliest: Some("2026-11-02T06:00:00Z".parse().unwrap()),
            due: Some("2026-11-02T20:00:00Z".parse().unwrap()),
            rrule: Some("FREQ=DAILY".into()),
            ..task()
        };
        let base = Item::Task(habit.clone());
        let once = Item::Task(Task { rrule: None, summary: "Once".into(), ..habit.clone() });
        let goal = Item::Task(Task { goal: Some(3), priority: 1, ..habit });
        for (once_at, goal_at) in [("1", "2"), ("2", "1")] {
            let Item::Task(m) = merge(Some(&base), (&once, once_at), (&goal, goal_at), &tz) else { panic!() };
            assert_eq!((m.summary.as_str(), m.priority, m.rrule, m.goal), ("Once", 1, None, None));
        }
    }

    #[test]
    fn checklist_ticks_from_both_sides_survive() {
        use crate::checklist::{Op, Tick};
        let tz = TimeZone::UTC;
        let tick = |at: &str| Tick { at: at.parse().unwrap(), occurrence: None, key: "k".into(), op: Op::Add(1) };
        let base = Task { ticks: vec![tick("2026-12-02T07:00:00Z")], ..task() };
        let local = Task { ticks: vec![tick("2026-12-02T07:00:00Z"), tick("2026-12-02T08:00:00Z")], ..task() };
        let remote = Task { ticks: vec![tick("2026-12-02T09:00:00Z")], summary: "renamed".into(), ..task() };
        let merged = merge(Some(&Item::Task(base)), (&Item::Task(local), "2"), (&Item::Task(remote), "1"), &tz);
        let Item::Task(m) = merged else { panic!() };
        // Remote dropped the 07:00 tick (e.g. pruned), both new ones stay.
        assert_eq!(m.ticks, vec![tick("2026-12-02T08:00:00Z"), tick("2026-12-02T09:00:00Z")]);
        assert_eq!(m.summary, "renamed");
    }

    /// Both sides contain two versions that did not know of each other, and only one of them can be
    /// the base: what is as in the other one is no edit either.
    #[test]
    fn what_a_side_has_from_any_shared_version_is_not_its_edit() {
        let tz = TimeZone::UTC;
        let tick = |at: &str| crate::checklist::Tick {
            at: at.parse().unwrap(),
            occurrence: None,
            key: "k".into(),
            op: crate::checklist::Op::Add(1),
        };
        let one = Item::Task(Task { summary: "one".into(), ..task() });
        let two = Item::Task(Task { priority: 1, ticks: vec![tick("2026-12-02T07:00:00Z")], ..task() });
        let both = Task { summary: "one".into(), priority: 1, ticks: vec![tick("2026-12-02T07:00:00Z")], ..task() };
        let edited = Item::Task(Task { priority: 2, ticks: vec![], ..both.clone() });
        let other = Item::Task(Task { description: "note".into(), ..both.clone() });
        for (edited_at, other_at) in [("1", "2"), ("2", "1")] {
            let shared = std::slice::from_ref(&two);
            let m = merge_sharing(Some(&one), shared, (&edited, edited_at), (&other, other_at), &tz);
            let want = Task { priority: 2, ticks: vec![], description: "note".into(), ..both.clone() };
            assert_eq!(m, Item::Task(want));
        }
    }

    #[test]
    fn nothing_opens_if_the_shared_versions_do_not_agree() {
        let tz = TimeZone::UTC;
        let of = |encrypt| Item::Task(Task { encrypt, ..task() });
        for (base, mine) in [(true, true), (true, false), (false, true), (false, false)] {
            for at in [("1", "2"), ("2", "1")] {
                let m = merge_sharing(Some(&of(base)), &[of(!base)], (&of(mine), at.0), (&of(!mine), at.1), &tz);
                assert_eq!(m, of(true), "base {base}, mine {mine}");
            }
        }
        // Opened after everything both know: that counts.
        let m = merge_sharing(Some(&of(true)), &[of(true)], (&of(true), "2"), (&of(false), "1"), &tz);
        assert_eq!(m, of(false));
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
