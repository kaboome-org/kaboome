//! Which damages a record has been through, and from which version two sides merge after
//! them (see `Over`).
//!
//! Between two damages every version of a record builds on the one before: a *stretch*, named
//! by the damage it begins with (`""`: before the first). A device that writes over a damaged
//! record goes on from the version it knew, which may lack what others wrote after it. So a
//! version says for every earlier stretch how far it contains it. Clocks only tell the order
//! within a stretch.

use super::*;

/// A version and its clock.
type Version = (Item, String);

/// A record that was once written over a damaged one, see `Over`.
#[derive(Clone)]
pub(super) struct WrittenOver {
    /// The stretch the version belongs to: the etag of the entry damaged last.
    pub damage: String,
    /// What it contains of earlier stretches, the last one known last. Never empty.
    pub contains: Vec<Contained>,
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
    /// More versions both sides contain, which `base` may not.
    pub shared: Vec<Item>,
    /// This device hears of a damage for the first time.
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
        let (stretch, mut contains) = noted.map_or_else(Default::default, |n| (n.damage, n.contains));
        contains.retain(|c| c.stretch != stretch);
        contains.push(Contained { stretch, newest: last });
        WrittenOver { damage: damaged, contains, unsent: false, only_last: false }
    }

    fn names(&self, damage: &str) -> bool {
        self.damage == damage || of(&self.contains, damage).is_some()
    }

    /// `self` belongs to the version that stands at the provider now. `mine` is the one this
    /// device last knew there, and `noted` what it noted with it.
    pub fn heard(self, noted: Option<&WrittenOver>, mine: Option<Version>) -> Heard {
        let stretch = noted.map_or("", |n| &n.damage);
        let known: &[Contained] = noted.map_or(&[], |n| &n.contains);
        let base = if stretch == self.damage {
            mine.clone()
        } else if self.only_last {
            self.contains[0].newest.as_ref().zip(mine.as_ref()).map(|(a, b)| older(a, b))
        } else if let Some(c) = of(&self.contains, stretch) {
            c.newest.as_ref().zip(mine.as_ref()).map(|(a, b)| older(a, b))
        } else {
            // Its writer knew nothing of this device's stretch: from an earlier one, then.
            let shared = |c: &Contained| Some(older(c.newest.as_ref()?, of(known, &c.stretch)?.newest.as_ref()?));
            self.contains.iter().rev().find_map(shared)
        };
        // On both sides of a damage somebody may have merged the same versions.
        let mut shared = Vec::new();
        if !self.only_last && (stretch != self.damage || noted.is_some_and(|n| n.unsent)) {
            let own = known.iter().map(|c| (&*c.stretch, c.newest.as_ref())).chain([(stretch, mine.as_ref())]);
            for (stretch, own) in own {
                let theirs = of(&self.contains, stretch).map(|c| c.newest.as_ref());
                let both = if stretch == self.damage {
                    own.cloned()
                } else {
                    theirs.flatten().zip(own).map(|(a, b)| older(a, b))
                };
                shared.extend(both.map(|(i, _)| i));
            }
        }
        let ids = std::iter::once(&self.damage).chain(self.contains.iter().map(|c| &c.stretch));
        let news = ids.filter(|id| !id.is_empty()).any(|id| !noted.is_some_and(|n| n.names(id)));

        // What comes of the merge contains both sides.
        let mut over = WrittenOver { unsent: false, only_last: false, ..self };
        let mut more = false;
        let own = known.iter().map(|c| (c.stretch.as_str(), c.newest.clone())).chain([(stretch, mine)]);
        for (stretch, version) in own.filter(|(s, v)| *s != over.damage && v.is_some()).collect::<Vec<_>>() {
            let said_more = add(&mut over.contains, stretch, version);
            // An older version of the app drops all but one: not sent again each time.
            more |= said_more && (!self.only_last || stretch.is_empty());
        }
        over.unsent = more;
        Heard { over, base, shared, news }
    }
}
