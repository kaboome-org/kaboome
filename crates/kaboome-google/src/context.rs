//! Context calendars: calendars other people share with the user (a colleague's,
//! the family calendar …), read through one of the user's signed-in accounts.
//! Kaboome does not plan with them and never writes to them; it only keeps a
//! read-only copy in `data/context/calendars/<id>.ics`, so a local assistant
//! can see what is going on around the human.
//!
//! The list is kept per device in the folder's database (meta
//! `context.calendars`), not in `data/`: which calendars are copied into the
//! folder is the human's choice, not something a harness editing it can change.

use std::path::PathBuf;

use jiff::{Timestamp, ToSpan};
use kaboome_core::google::{CalendarChoice, RemoteEvent};
use kaboome_core::ics::{self, Component, Prop};
use kaboome_core::model::Account;
use kaboome_core::vault::Vault;
use serde::{Deserialize, Serialize};

use crate::device::{self, Res};

const KEY: &str = "context.calendars";
/// How often a calendar is read again.
const EVERY_SECS: i64 = 3600;
/// The window copied: a month back, half a year ahead.
const DAYS_BACK: i64 = 30;
const DAYS_AHEAD: i64 = 183;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ContextCalendar {
    /// File name in `data/context/calendars/` (without `.ics`).
    pub id: String,
    pub name: String,
    /// The Kaboome calendar (signed-in account) it is read through.
    pub account: String,
    /// The provider's id of the shared calendar.
    pub calendar: String,
    /// When it was last read successfully (RFC 3339), and the last error.
    #[serde(default)]
    pub fetched: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

pub fn list(v: &Vault) -> Res<Vec<ContextCalendar>> {
    // Entries of the first version (public links) have no account: dropped.
    let raw = match v.meta(KEY)? {
        Some(raw) => raw,
        None => return Ok(vec![]),
    };
    let all: Vec<serde_json::Value> = serde_json::from_slice(&raw)?;
    Ok(all.into_iter().filter_map(|c| serde_json::from_value(c).ok()).collect())
}

fn save(v: &Vault, all: &[ContextCalendar]) -> Res<()> {
    v.set_meta(KEY, &serde_json::to_vec(all)?)?;
    Ok(())
}

fn dir(v: &Vault) -> PathBuf {
    v.data_dir().join("context").join("calendars")
}

fn account(v: &Vault, id: &str) -> Res<Account> {
    v.accounts()?.into_iter().map(|a| a.id).find(|a| a.as_str() == id).ok_or_else(|| format!("no calendar {id}").into())
}

/// Calendars of `account` that could become context calendars: all it can
/// read, without the one Kaboome already syncs for it and its data calendar.
pub fn choices(v: &Vault, account_id: &str) -> Res<Vec<CalendarChoice>> {
    let a = account(v, account_id)?;
    let mut api = device::account_api(v, a)?.ok_or("not signed in on this device")?;
    let bound = device::calendar(v, a)?;
    let mut out = api.readable_calendars(a)?;
    out.retain(|c| match bound.as_deref() {
        Some(id) => c.id != id,
        None => !c.primary,
    });
    Ok(out)
}

/// A file name from the name: lower case letters, digits and dashes.
fn slug(name: &str, taken: &[ContextCalendar]) -> String {
    let mut s: String = name
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'ä' => 'a',
            'ö' => 'o',
            'ü' => 'u',
            'ß' => 's',
            c if c.is_ascii_alphanumeric() => c,
            _ => '-',
        })
        .collect();
    s = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    if s.is_empty() {
        s = "calendar".into();
    }
    s.truncate(60);
    let base = s.clone();
    let mut n = 2;
    while taken.iter().any(|c| c.id == s) {
        s = format!("{base}-{n}");
        n += 1;
    }
    s
}

/// The events as an iCalendar file: what was planned, where and by whom.
fn to_ics(v: &Vault, c: &ContextCalendar, events: &[RemoteEvent]) -> String {
    let tz = v.tz();
    let utc = |t: Timestamp| t.strftime("%Y%m%dT%H%M%SZ").to_string();
    let day = |t: Timestamp| t.to_zoned_datetime(tz.clone()).date().strftime("%Y%m%d").to_string();
    let mut cal = Component::new("VCALENDAR");
    cal.push(Prop::new("VERSION", "2.0"));
    cal.push(Prop::new("PRODID", "-//Kaboome//context calendar//EN"));
    cal.push_text("X-WR-CALNAME", &c.name);
    for e in events.iter().filter(|e| !e.cancelled && !e.declined) {
        let mut ev = Component::new("VEVENT");
        ev.push(Prop::new("UID", e.id.clone()));
        if e.all_day {
            ev.push(Prop::new("DTSTART", day(e.start)).with_param("VALUE", "DATE"));
            ev.push(Prop::new("DTEND", day(e.end)).with_param("VALUE", "DATE"));
        } else {
            ev.push(Prop::new("DTSTART", utc(e.start)));
            ev.push(Prop::new("DTEND", utc(e.end)));
        }
        // Free/busy-only calendars have no titles.
        ev.push_text("SUMMARY", if e.summary.is_empty() { "busy" } else { &e.summary });
        for (k, t) in [("LOCATION", &e.location), ("DESCRIPTION", &e.description)] {
            if !t.is_empty() {
                ev.push_text(k, t);
            }
        }
        if let Some(o) = &e.organizer {
            ev.push(Prop::new("ORGANIZER", o.clone()));
        }
        ev.push(Prop::new("TRANSP", if e.busy { "OPAQUE" } else { "TRANSPARENT" }));
        cal.children.push(ev);
    }
    ics::write(&cal)
}

fn fetch(v: &Vault, c: &ContextCalendar) -> Res<String> {
    let a = account(v, &c.account)?;
    let mut api = device::account_api(v, a)?.ok_or("not signed in on this device")?;
    let now = Timestamp::now();
    let from = now.checked_sub((DAYS_BACK * 24).hours())?;
    let to = now.checked_add((DAYS_AHEAD * 24).hours())?;
    let mut events = api.read_window(a, &c.calendar, from, to)?;
    events.sort_by(|x, y| (x.start, &x.id).cmp(&(y.start, &y.id)));
    Ok(to_ics(v, c, &events))
}

fn store(v: &Vault, c: &ContextCalendar, text: &str) -> Res<()> {
    let d = dir(v);
    std::fs::create_dir_all(&d)?;
    let path = d.join(format!("{}.ics", c.id));
    if std::fs::read_to_string(&path).ok().as_deref() != Some(text) {
        let tmp = d.join(format!(".{}.tmp", c.id));
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)?;
    }
    Ok(())
}

/// The README lists what is there; files of removed calendars are deleted.
fn tidy(v: &Vault, all: &[ContextCalendar]) -> Res<()> {
    let d = dir(v);
    if !d.exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(&d)? {
        let p = entry?.path();
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        if p.extension().is_some_and(|e| e == "ics") && !all.iter().any(|c| c.id == stem) {
            std::fs::remove_file(&p)?;
        }
    }
    let mut s = String::from(
        "# Context calendars\n\nCalendars other people share with the human (colleagues, family …), chosen in \
         Kaboome. Kaboome reads them every hour (a month back, half a year ahead) and overwrites these files: read \
         them, do not edit them. They are not the human's own appointments: Kaboome does not plan with them, they \
         are not reviewed and not synced. Use them to know what is going on around the human, for example when \
         proposing times.\n\n| File | Calendar |\n|---|---|\n",
    );
    for c in all {
        s.push_str(&format!("| `{}.ics` | {} |\n", c.id, c.name.replace('|', "/")));
    }
    let readme = d.join("README.md");
    if std::fs::read_to_string(&readme).ok().as_deref() != Some(s.as_str()) {
        std::fs::write(readme, s)?;
    }
    Ok(())
}

/// Adds a shared calendar of a signed-in account and reads it right away.
pub fn add(v: &Vault, account_id: &str, calendar: &str, name: &str) -> Res<ContextCalendar> {
    account(v, account_id)?;
    let mut all = list(v)?;
    if all.iter().any(|c| c.account == account_id && c.calendar == calendar) {
        return Err("this calendar is already there".into());
    }
    let name = if name.trim().is_empty() { "Calendar".to_owned() } else { name.trim().to_owned() };
    let mut c = ContextCalendar {
        id: slug(&name, &all),
        name,
        account: account_id.to_owned(),
        calendar: calendar.to_owned(),
        fetched: None,
        error: None,
    };
    let text = fetch(v, &c)?;
    c.fetched = Some(Timestamp::now().to_string());
    store(v, &c, &text)?;
    all.push(c.clone());
    save(v, &all)?;
    tidy(v, &all)?;
    Ok(c)
}

pub fn remove(v: &Vault, id: &str) -> Res<()> {
    let mut all = list(v)?;
    all.retain(|c| c.id != id);
    save(v, &all)?;
    tidy(v, &all)
}

/// Reads the calendars that are due (all with `force`). Errors stay with each
/// calendar (shown in the app); this never fails a sync.
pub fn refresh(v: &Vault, force: bool) -> Res<()> {
    let mut all = list(v)?;
    let now = Timestamp::now();
    let mut changed = false;
    for c in all.iter_mut() {
        let last = c.fetched.as_deref().and_then(|t| t.parse::<Timestamp>().ok());
        let due = force || c.error.is_some() || last.is_none_or(|t| now.as_second() - t.as_second() >= EVERY_SECS);
        if !due {
            continue;
        }
        changed = true;
        match fetch(v, c).and_then(|text| store(v, c, &text)) {
            Ok(()) => {
                c.fetched = Some(now.to_string());
                c.error = None;
            }
            Err(e) => c.error = Some(e.to_string()),
        }
    }
    if changed {
        save(v, &all)?;
    }
    // Also removes what the first version (public links) left behind.
    tidy(v, &all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let taken = vec![ContextCalendar {
            id: "anna".into(),
            name: String::new(),
            account: "work".into(),
            calendar: String::new(),
            fetched: None,
            error: None,
        }];
        assert_eq!(slug("Familie Müller", &[]), "familie-muller");
        assert_eq!(slug("Anna", &taken), "anna-2");
        assert_eq!(slug("  !!  ", &[]), "calendar");
    }
}
