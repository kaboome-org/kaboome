//! Human-readable, field-level view of items for the review.

use jiff::civil::Weekday;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};

use crate::model::{Item, Origin, Transp};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldChange {
    pub label: String,
    pub before: String,
    pub after: String,
}

/// All displayable fields of an item, in a stable order. Empty values are omitted.
pub fn fields(item: &Item, tz: &TimeZone) -> Vec<Field> {
    let mut out = Vec::new();
    let mut push = |label: String, value: String| {
        if !value.is_empty() {
            out.push(Field { label, value });
        }
    };
    match item {
        Item::Event(e) => {
            push(t!("field.type"), t!("value.event"));
            push(t!("field.title"), e.summary.clone());
            push(t!("field.account"), e.account.as_str().into());
            push(t!("field.time"), span(e.start, e.end, tz));
            push(t!("field.fixed"), if e.fixed { t!("value.yes") } else { String::new() });
            push(t!("field.location"), e.location.clone());
            push(t!("field.description"), e.description.clone());
            push(
                t!("field.repeat"),
                e.rrule.as_deref().map(|r| crate::recur::describe(r, e.start, tz)).unwrap_or_default(),
            );
            push(t!("field.transp"), transp(e.transp));
            push(t!("field.attendees"), e.attendees.iter().map(attendee).collect::<Vec<_>>().join(", "));
            let details = e.conference.iter().chain(&e.dial_in.id).chain(&e.dial_in.phones).cloned().collect::<Vec<_>>();
            push(t!("field.conference"), details.join("\n"));
            if e.origin == Origin::Local && !e.attendees.is_empty() {
                push(
                    t!("field.invite"),
                    match e.invite {
                        crate::model::Invite::Private => t!("value.invitePrivate"),
                        crate::model::Invite::Open => t!("value.inviteOpen"),
                        crate::model::Invite::OpenDetails => t!("value.inviteOpenDetails"),
                        crate::model::Invite::Neutral => t!("value.inviteNeutral"),
                    },
                );
            }
            push(t!("field.checked"), e.done.iter().map(|d| local(*d, tz)).collect::<Vec<_>>().join(", "));
            push(
                t!("field.also"),
                e.also
                    .iter()
                    .map(|(a, v)| match v {
                        crate::model::Visibility::Busy => t!("value.alsoBusy", account = a.as_str()),
                        crate::model::Visibility::Details => t!("value.alsoDetails", account = a.as_str()),
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
            );
            push(
                t!("field.atGoogle"),
                match (e.origin, e.encrypt) {
                    (Origin::Google, _) => t!("value.nativeGoogle"),
                    (Origin::Local, true) => t!("value.encrypted"),
                    (Origin::Local, false) => t!("value.plaintext"),
                },
            );
        }
        Item::Task(task) => {
            push(t!("field.type"), t!("value.task"));
            push(t!("field.title"), task.summary.clone());
            push(t!("field.account"), task.account.as_str().into());
            push(t!("field.priority"), if task.priority == 0 { t!("value.none") } else { task.priority.to_string() });
            push(t!("field.effort"), dur(task.duration));
            push(t!("field.category"), task.category.clone());
            push(t!("field.day"), task.day.map(|d| d.strftime("%a %Y-%m-%d").to_string()).unwrap_or_default());
            push(t!("field.focusBlock"), task.block.clone().unwrap_or_default());
            push(t!("field.earliest"), task.earliest.map(|s| local(s, tz)).unwrap_or_default());
            push(t!("field.deadline"), task.due.map(|d| local(d, tz)).unwrap_or_default());
            push(t!("field.repeat"), repeat(task.rrule.as_deref(), task.earliest.or(task.due), tz));
            push(t!("field.goal"), task.goal.map(|g| t!("value.goal", days = g)).unwrap_or_default());
            push(t!("field.status"), if task.done { t!("value.done") } else { t!("value.open") });
            let days = task.done_at.iter().map(|d| task.date_of(*d, tz).strftime("%a %Y-%m-%d").to_string());
            push(t!("field.checked"), days.collect::<Vec<_>>().join(", "));
            push(t!("field.description"), task.description.clone());
            push(t!("field.atGoogle"), if task.encrypt { t!("value.encrypted") } else { t!("value.plaintext") });
        }
        Item::Block(b) => {
            push(t!("field.type"), t!("value.block"));
            push(t!("field.title"), b.summary.clone());
            push(t!("field.task"), b.task_uid.clone().unwrap_or_else(|| t!("value.focus")));
            push(t!("field.time"), span(b.start, b.end, tz));
            push(t!("field.transp"), transp(b.transp));
            push(t!("field.pinned"), if b.pinned { t!("value.yes") } else { String::new() });
            push(
                t!("field.status"),
                match b.status {
                    crate::model::BlockStatus::Planned => t!("value.planned"),
                    crate::model::BlockStatus::Running => t!("value.running"),
                    crate::model::BlockStatus::Worked => t!("value.worked"),
                },
            );
        }
        Item::State(st) => {
            push(t!("field.type"), t!("value.state"));
            push(t!("field.title"), st.summary.clone());
            push(
                t!("field.time"),
                match st.end {
                    Some(e) => span(st.start, e, tz),
                    None => format!("{} – {}", local(st.start, tz), t!("value.untilFurther")),
                },
            );
            push(t!("field.description"), st.description.clone());
            push(t!("field.repeat"), repeat(st.rrule.as_deref(), Some(st.start), tz));
            push(t!("field.rules"), st.rules.iter().map(|r| r.encode()).collect::<Vec<_>>().join(", "));
        }
    }
    out
}

fn repeat(rule: Option<&str>, start: Option<Timestamp>, tz: &TimeZone) -> String {
    rule.map(|r| crate::recur::describe(r, start.unwrap_or(Timestamp::UNIX_EPOCH), tz)).unwrap_or_default()
}

/// Fields whose displayed value differs; a field missing on one side shows as "–".
pub fn changes(before: &Item, after: &Item, tz: &TimeZone) -> Vec<FieldChange> {
    let (b, a) = (fields(before, tz), fields(after, tz));
    let mut labels: Vec<String> = b.iter().map(|f| f.label.clone()).collect();
    for f in &a {
        if !labels.contains(&f.label) {
            labels.push(f.label.clone());
        }
    }
    let get = |v: &[Field], l: &str| v.iter().find(|f| f.label == l).map_or("–".to_owned(), |f| f.value.clone());
    labels
        .into_iter()
        .filter_map(|l| {
            let (before, after) = (get(&b, &l), get(&a, &l));
            (before != after).then_some(FieldChange { label: l, before, after })
        })
        .collect()
}

pub fn local(t: Timestamp, tz: &TimeZone) -> String {
    let z = t.to_zoned_datetime(tz.clone());
    let day: String = weekday(z.weekday()).chars().take(2).collect();
    format!("{day} {} {}", z.strftime(&t!("date.format")), z.strftime("%H:%M"))
}

/// "Monday, 2026-11-02"
pub fn day_heading(t: Timestamp, tz: &TimeZone) -> String {
    let z = t.to_zoned_datetime(tz.clone());
    format!("{}, {}", weekday(z.weekday()), z.strftime(&t!("date.format")))
}

/// Name of the weekday in the UI language.
fn weekday(w: Weekday) -> String {
    let names = t!("date.weekdays");
    names.split(',').nth(w.to_monday_zero_offset() as usize).unwrap_or_default().to_owned()
}

fn span(s: Timestamp, e: Timestamp, tz: &TimeZone) -> String {
    let (zs, ze) = (s.to_zoned_datetime(tz.clone()), e.to_zoned_datetime(tz.clone()));
    if zs.date() == ze.date() {
        format!("{} – {}", local(s, tz), ze.strftime("%H:%M"))
    } else {
        format!("{} – {}", local(s, tz), local(e, tz))
    }
}

/// "Jane Doe <jane@x.org> (accepted)": address and answer, so a change of
/// either shows in the review.
fn attendee(a: &crate::model::Attendee) -> String {
    let address = a.address.trim_start_matches("mailto:");
    let who = if a.name.is_empty() { address.to_owned() } else { format!("{} <{address}>", a.name) };
    let status = match a.status.as_str() {
        "ACCEPTED" => t!("value.accepted"),
        "DECLINED" => t!("value.declined"),
        "TENTATIVE" => t!("value.tentative"),
        "NEEDS-ACTION" => t!("value.noAnswer"),
        _ => String::new(),
    };
    let notes: Vec<String> = [status, if a.optional { t!("value.optional") } else { String::new() }]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
    if notes.is_empty() { who } else { format!("{who} ({})", notes.join(", ")) }
}

fn transp(t: Transp) -> String {
    match t {
        Transp::Busy => t!("value.busy"),
        Transp::Free => t!("value.free"),
    }
}

pub fn dur(d: SignedDuration) -> String {
    let m = d.as_mins();
    match (m / 60, m % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Attendee;

    /// A change must not look like none (#169).
    #[test]
    fn another_repetition_of_a_task_or_state_is_shown() {
        let tz = TimeZone::UTC;
        let read = |kind: &str, rule: &str| {
            let (c, more) = if kind == "task" {
                ("VTODO", "DUE:20261102T200000Z\r\nX-KABOOME-DURATION:PT30M\r\n")
            } else {
                ("VEVENT", "DTEND:20261102T200000Z\r\nX-KABOOME-KIND:state\r\n")
            };
            let ics = format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:{c}\r\nUID:u\r\nSUMMARY:Sport\r\nDTSTART:20261102T070000Z\r\n{more}RRULE:{rule}\r\nEND:{c}\r\nEND:VCALENDAR\r\n"
            );
            let path = if kind == "task" { "tasks/u.ics" } else { "states/u.ics" };
            Item::from_ics(&ics, path, &tz).unwrap()
        };
        for kind in ["task", "state"] {
            let changed = changes(&read(kind, "FREQ=DAILY"), &read(kind, "FREQ=WEEKLY"), &tz);
            assert_eq!(changed.len(), 1, "{kind}: {changed:?}");
            assert_eq!(changed[0].label, t!("field.repeat"));
            assert_ne!(changed[0].before, changed[0].after);
        }
    }

    #[test]
    fn attendees_show_address_and_answer() {
        let a = |status: &str, optional: bool| Attendee {
            address: "mailto:jane@x.org".into(),
            name: "Jane".into(),
            status: status.into(),
            resource: false,
            optional,
            tag: String::new(),
        };
        assert_eq!(attendee(&a("", false)), "Jane <jane@x.org>");
        assert_eq!(attendee(&a("ACCEPTED", false)), "Jane <jane@x.org> (accepted)");
        assert_eq!(attendee(&a("", true)), "Jane <jane@x.org> (optional)");
        assert_eq!(attendee(&a("DECLINED", true)), "Jane <jane@x.org> (declined, optional)");
    }
}
