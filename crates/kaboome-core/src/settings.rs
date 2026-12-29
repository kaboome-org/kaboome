//! The planner settings the user chooses in the app, synced between devices.
//!
//! Every device must plan with the same values, or they would keep moving each
//! other's blocks. So what was changed is one encrypted record in the data
//! calendar (see `sync.rs`), merged setting by setting: the newer HLC wins.
//! What nobody changed is not in it and stays at its default.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::schedule::Settings;

/// Everything here is in steps of the planner's grid.
const STEP: u16 = 15;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub value: u16,
    /// When it last changed (hybrid logical clock, see `Vault::tick`).
    pub hlc: String,
}

/// Changed settings by name. Names a newer version added are kept and passed on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Shared(pub BTreeMap<String, Entry>);

/// The settings of the planner the app shows, in minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Planner {
    /// Between two focus blocks of a day; 0: none.
    pub focus_break_mins: u16,
    pub focus_min_mins: u16,
    pub focus_max_mins: u16,
    /// From this length on a gap is a free window (see `Vault::free_window`).
    pub free_window_mins: u16,
}

impl Planner {
    pub fn of(s: &Settings) -> Planner {
        Planner {
            focus_break_mins: s.focus_break_mins,
            focus_min_mins: s.focus_min_mins,
            focus_max_mins: s.focus_max_mins,
            free_window_mins: s.free_window_mins,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.named().iter().all(|(n, v)| allowed(n, *v)) && self.focus_min_mins <= self.focus_max_mins
    }

    fn named(&self) -> [(&'static str, u16); 4] {
        [
            ("focus_break_mins", self.focus_break_mins),
            ("focus_min_mins", self.focus_min_mins),
            ("focus_max_mins", self.focus_max_mins),
            ("free_window_mins", self.free_window_mins),
        ]
    }
}

fn allowed(name: &str, value: u16) -> bool {
    let range = match name {
        "focus_break_mins" => 0..=60,
        "focus_min_mins" => 15..=120,
        "focus_max_mins" => 30..=240,
        "free_window_mins" => 15..=120,
        _ => return false,
    };
    range.contains(&value) && value.is_multiple_of(STEP)
}

impl Shared {
    /// Enters what differs between `before` and `after`, as changed at `hlc`.
    pub fn change(&mut self, before: &Planner, after: &Planner, hlc: &str) {
        for ((name, old), (_, new)) in before.named().into_iter().zip(after.named()) {
            if old != new {
                self.0.insert(name.to_owned(), Entry { value: new, hlc: hlc.to_owned() });
            }
        }
    }

    /// Setting by setting, the newer HLC wins.
    pub fn merge(&mut self, other: &Shared) {
        for (name, theirs) in &other.0 {
            if self.0.get(name).is_none_or(|mine| mine.hlc < theirs.hlc) {
                self.0.insert(name.clone(), theirs.clone());
            }
        }
    }

    /// The settings to plan with: the same on every device that has this record.
    pub fn apply(&self, s: &mut Settings) {
        for (name, e) in self.0.iter().filter(|(n, e)| allowed(n, e.value)) {
            match name.as_str() {
                "focus_break_mins" => s.focus_break_mins = e.value,
                "focus_min_mins" => s.focus_min_mins = e.value,
                "focus_max_mins" => s.focus_max_mins = e.value,
                "free_window_mins" => s.free_window_mins = e.value,
                _ => {}
            }
        }
        // The shortest raised here, the longest lowered there: each was fine on its own.
        s.focus_max_mins = s.focus_max_mins.max(s.focus_min_mins);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_sensible_values_are_taken() {
        let ok = Planner::of(&Settings::default());
        assert!(ok.is_valid());
        assert!(Planner { focus_break_mins: 0, ..ok }.is_valid());
        for bad in [
            Planner { focus_break_mins: 10, ..ok },
            Planner { focus_break_mins: 75, ..ok },
            Planner { focus_min_mins: 0, ..ok },
            Planner { focus_min_mins: 90, focus_max_mins: 60, ..ok },
            Planner { free_window_mins: 0, ..ok },
        ] {
            assert!(!bad.is_valid(), "{bad:?}");
        }
        // From elsewhere: ignored rather than planned with.
        let mut s = Settings::default();
        let odd = |v| Entry { value: v, hlc: "1".into() };
        Shared([("focus_max_mins".into(), odd(0)), ("later".into(), odd(7))].into()).apply(&mut s);
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn both_ends_changed_apart_still_give_one_plan() {
        let base = Planner::of(&Settings::default());
        let (mut a, mut b) = (Shared::default(), Shared::default());
        a.change(&base, &Planner { focus_min_mins: 90, ..base }, "1");
        b.change(&base, &Planner { focus_max_mins: 60, ..base }, "2");
        let (mut x, mut y) = (a.clone(), b.clone());
        x.merge(&b);
        y.merge(&a);
        assert_eq!(x, y);
        let mut s = Settings::default();
        x.apply(&mut s);
        assert_eq!((s.focus_min_mins, s.focus_max_mins), (90, 90));
    }
}
