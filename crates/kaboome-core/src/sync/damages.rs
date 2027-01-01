//! Which damages a record has been through, and from which version two sides merge after
//! them (see `Over`).
//!
//! Between two damages every version of a record builds on the one before: a *stretch*, named
//! by the damage it begins with (`""`: before the first). A device that writes over a damaged
//! record goes on from the version it knew, which may lack what others wrote after it: there
//! the stretches part. So a version says for every earlier stretch how far it contains it, and
//! of every stretch from which version it went on. Clocks only tell the order within a stretch.

use jiff::tz::TimeZone;

use super::*;

/// A version and its clock.
pub(super) type Version = (Item, String);
pub(super) type Fork = (String, Version);

/// A record that was once written over a damaged one, see `Over`.
#[derive(Clone)]
pub(super) struct WrittenOver {
    /// The stretch the version belongs to: the etag of the entry damaged last.
    pub damage: String,
    /// What it contains of earlier stretches, the last one known last. Never empty.
    pub contains: Vec<Contained>,
    /// By stretch: the one it went on from, and the newest version of that one which the version
    /// named in `contains` has in it. For the own stretch: the version it began with.
    pub forks: BTreeMap<String, Fork>,
    /// `contains` says more than the record does. The others must hear of that, even if
    /// nothing else has changed: one of them may take an old version for a new one.
    pub unsent: bool,
    /// Written by a version up to 0.4.0, which knows only the last damage and not to which
    /// stretch the version known before it belongs.
    pub only_last: bool,
}

#[derive(Clone)]
pub(super) struct Contained {
    pub stretch: String,
    /// The newest version of that stretch that is contained, if known.
    pub newest: Option<Version>,
}

/// What comes of comparing two of them.
pub(super) struct Heard {
    /// To note with the merged version.
    pub over: WrittenOver,
    /// The version both sides share, if known.
    pub base: Option<Version>,
    /// If it is only one of several that both sides contain, as the record does not say where
    /// they parted: all of them.
    pub shared: Vec<Item>,
    /// This device hears of the last damage for the first time.
    pub news: bool,
}

fn older(a: &Version, b: &Version) -> Version {
    if a.1 <= b.1 { a.clone() } else { b.clone() }
}

fn of<'a>(contains: &'a [Contained], stretch: &str) -> Option<&'a Contained> {
    contains.iter().find(|c| c.stretch == stretch)
}

/// Puts in a version. Returns whether that says more than before.
fn add(contains: &mut Vec<Contained>, stretch: &str, version: Option<Version>) -> bool {
    match contains.iter_mut().find(|c| c.stretch == stretch) {
        None => {
            contains.push(Contained { stretch: stretch.to_owned(), newest: version });
            true
        }
        Some(c) => match (&c.newest, version) {
            (Some(there), Some(v)) if v.1 > there.1 => {
                c.newest = Some(v);
                true
            }
            // Left out, perhaps for its length: not sent again for that.
            (None, Some(v)) => {
                c.newest = Some(v);
                false
            }
            _ => false,
        },
    }
}

impl WrittenOver {
    /// For a version written over the entry `damaged`, whose writer knew `last` and what was
    /// `noted` with it.
    pub fn found(damaged: String, last: Option<Version>, noted: Option<WrittenOver>) -> WrittenOver {
        let fork = noted.as_ref().and_then(|n| n.fork_of_last());
        let (stretch, mut contains, mut forks) =
            noted.map_or_else(Default::default, |n| (n.damage, n.contains, n.forks));
        contains.retain(|c| c.stretch != stretch);
        forks.extend(fork.map(|f| (stretch.clone(), f)));
        if let Some(last) = &last {
            forks.insert(damaged.clone(), (stretch.clone(), last.clone()));
        }
        contains.push(Contained { stretch, newest: last });
        WrittenOver { damage: damaged, contains, forks, unsent: false, only_last: false }
    }

    /// The fork of the version at the provider that this was noted with.
    fn fork_of_last(&self) -> Option<Fork> {
        let (from, began) = self.forks.get(&self.damage)?;
        // What is noted may be more than that version says.
        let now = of(&self.contains, from).and_then(|c| c.newest.clone()).filter(|_| !self.unsent);
        Some((from.clone(), now.unwrap_or_else(|| began.clone())))
    }

    /// What two sides have in common that both contain these versions, one of each stretch: what
    /// one stretch changed since it took over another is put into that one. `None`: a fork is
    /// not known (left out for the length, or dropped by an older version of the app).
    fn joined(shared: &[(&str, Version, Option<&Fork>)], tz: &TimeZone) -> Option<Version> {
        let mut shared = shared.to_vec();
        let mut out: Option<Version> = None;
        while !shared.is_empty() {
            // Those that others went on from come first.
            let first = |f: Option<&Fork>| !f.is_some_and(|(from, _)| shared.iter().any(|(s, ..)| s == from));
            let n = shared.iter().position(|(_, _, f)| first(*f)).unwrap_or(0);
            let (_, v, fork) = shared.remove(n);
            out = Some(match (out, fork) {
                (None, _) => v,
                (Some(o), Some((_, fork))) => (merge(Some(&fork.0), (&o.0, &o.1), (&v.0, &v.1), tz), o.1.max(v.1)),
                (Some(_), None) => return None,
            });
        }
        out
    }

    fn names(&self, damage: &str) -> bool {
        self.damage == damage || of(&self.contains, damage).is_some()
    }

    /// `self` belongs to the version that stands at the provider now. `mine` is the one this
    /// device last knew there, and `noted` what it noted with it.
    pub fn heard(self, noted: Option<&WrittenOver>, mine: Option<Version>, tz: &TimeZone) -> Heard {
        let stretch = noted.map_or("", |n| &n.damage);
        let known: &[Contained] = noted.map_or(&[], |n| &n.contains);
        let mut over = WrittenOver { unsent: false, ..self };
        let last = noted.and_then(|n| n.fork_of_last());
        let fork = |s: &str| if s == stretch { last.as_ref() } else { noted.and_then(|n| n.forks.get(s)) };
        let mut guess = Vec::new();
        let base = if over.only_last && stretch != over.damage {
            over.contains[0].newest.as_ref().zip(mine.as_ref()).map(|(a, b)| older(a, b))
        } else if stretch == over.damage && !noted.is_some_and(|n| n.unsent) {
            mine.clone()
        } else {
            // On both sides of a damage somebody may have merged the same versions.
            let own = known.iter().map(|c| (&*c.stretch, c.newest.as_ref())).chain([(stretch, mine.as_ref())]);
            let shared = own.filter_map(|(stretch, own)| {
                let own = own?;
                if stretch == over.damage {
                    return Some((stretch, own.clone(), fork(stretch)));
                }
                let theirs = of(&over.contains, stretch)?.newest.as_ref()?;
                Some(match theirs.1 <= own.1 {
                    true => (stretch, theirs.clone(), over.forks.get(stretch)),
                    false => (stretch, own.clone(), fork(stretch)),
                })
            });
            let shared: Vec<_> = shared.collect();
            WrittenOver::joined(&shared, tz).or_else(|| {
                // The one of this device's own stretch, or else of the newest known.
                let newest = |s: &str| over.contains.iter().position(|c| c.stretch == s);
                let one = shared.iter().max_by_key(|(s, ..)| (*s == stretch, newest(s)))?.1.clone();
                guess = shared.into_iter().map(|(_, v, _)| v.0).collect();
                Some(one)
            })
        };
        // Damages follow one another: what was decided after the last one was after all of them.
        let news = !noted.is_some_and(|n| n.names(&over.damage));

        // What comes of the merge contains both sides.
        let mut more = false;
        let own = known.iter().map(|c| (c.stretch.as_str(), c.newest.clone())).chain([(stretch, mine)]);
        for (stretch, version) in own.filter(|(s, v)| *s != over.damage && v.is_some()).collect::<Vec<_>>() {
            let said_more = add(&mut over.contains, stretch, version);
            if said_more {
                over.forks.extend(fork(stretch).map(|f| (stretch.to_owned(), f.clone())));
            }
            // An older version of the app drops all but one: not sent again each time.
            more |= said_more && (!over.only_last || stretch.is_empty());
        }
        // Dropped by an older version of the app, or for the length.
        for (s, fork) in noted.iter().flat_map(|n| &n.forks) {
            // It belongs to the version known here, not to a newer one.
            let clock = |c: &[Contained]| of(c, s).and_then(|c| c.newest.as_ref().map(|v| v.1.clone()));
            if *s == over.damage || clock(&over.contains) == clock(known) {
                over.forks.entry(s.clone()).or_insert_with(|| fork.clone());
            }
        }
        (over.unsent, over.only_last) = (more, false);
        Heard { over, base, shared: guess, news }
    }
}
