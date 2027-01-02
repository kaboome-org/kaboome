//! Meetings that schedule themselves (#277): the terms, their weeks and the user's answers.
//! Only the app has these commands. No tool and no MCP client can invite anybody.

use super::*;
use kaboome_core::standing::{Best, Fate, Guest, Hours, Reason, Reply, Terms, Why, monday};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct GuestDto {
    address: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    optional: bool,
}

/// `HH:MM`; `to` may be 24:00.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct HoursDto {
    /// 0 is Monday.
    day: u8,
    from: String,
    to: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct MeetingDto {
    /// Empty for a new one.
    uid: String,
    title: String,
    guests: Vec<GuestDto>,
    account: String,
    minutes: u16,
    every: u8,
    /// A day of the first week.
    first: String,
    best_day: u8,
    best_at: String,
    allowed: Vec<HoursDto>,
    priority: u8,
    timezone: String,
    paused: bool,
    /// Read-only: whether the user has agreed to what provider and guests see.
    #[serde(default, skip_deserializing)]
    confirmed: bool,
    /// Read-only: whether this device uses the calendar the user confirmed.
    #[serde(default, skip_deserializing)]
    sends: bool,
    #[serde(default, skip_deserializing)]
    weeks: Vec<WeekDto>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct WeekDto {
    /// UID of the event.
    event: String,
    monday: String,
    /// When it takes place. `None`: skipped.
    start: Option<String>,
    /// `no_slot`, `too_often`, `removed`, `asked`.
    skipped: Option<&'static str>,
    /// The user has not heard of it yet.
    news: bool,
    /// What the user has to decide, as it is too late to move it: `declined`, `conflict`.
    question: Option<&'static str>,
}

/// What `save_meeting` did.
#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Saved {
    /// Nothing yet: provider or guests would see what the user has not agreed to. This is what
    /// would be saved and has to be shown, with changes other devices made meanwhile, and
    /// what it is based on.
    Confirm {
        item: Box<MeetingDto>,
        shown: Option<Box<MeetingDto>>,
    },
    Saved(String),
}

fn time(mins: u16) -> String {
    format!("{:02}:{:02}", mins / 60, mins % 60)
}

fn mins(time: &str) -> Res<u16> {
    let parts = time.split_once(':').and_then(|(h, m)| Some((h.parse::<u16>().ok()?, m.parse::<u16>().ok()?)));
    parts
        .filter(|(h, m)| *h <= 24 && *m < 60 && h * 60 + m <= 1440)
        .map(|(h, m)| h * 60 + m)
        .ok_or_else(|| t!("meeting.badHours"))
}

/// As the page has them, not checked yet.
fn read(v: &Vault, item: &MeetingDto) -> Res<Terms> {
    let account = account_of(v, &item.account)?;
    let hours = |h: &HoursDto| Ok(Hours { day: h.day, from: mins(&h.from)?, to: mins(&h.to)? });
    Ok(Terms {
        title: item.title.trim().to_owned(),
        guests: item
            .guests
            .iter()
            .map(|g| Guest {
                address: g.address.trim().trim_start_matches("mailto:").to_owned(),
                name: g.name.clone(),
                optional: g.optional,
            })
            .collect(),
        account,
        minutes: item.minutes,
        every: item.every,
        first: item.first.parse().map_err(err)?,
        best: Best { day: item.best_day, at: mins(&item.best_at)? },
        allowed: item.allowed.iter().map(hours).collect::<Res<_>>()?,
        priority: item.priority.min(9),
        timezone: item.timezone.clone(),
        paused: item.paused,
        confirmed: None,
    })
}

fn check(v: &Vault, terms: &Terms) -> Res<()> {
    use kaboome_core::standing::Fault;
    if v.is_group(terms.account).map_err(err)? {
        return Err(t!("meeting.noGroup"));
    }
    terms.check().map_err(|f| match f {
        Fault::Title => t!("app.titleMissing"),
        Fault::Guests => t!("meeting.badGuests"),
        Fault::Minutes | Fault::Every => t!("meeting.badLength"),
        Fault::Hours => t!("meeting.badHours"),
        Fault::TimeZone => t!("meeting.badZone", zone = terms.timezone.clone()),
    })
}

/// What the user changed in the page, from `shown` to `to`, applied to the terms as they are now:
/// another device may have changed them while the page was open.
fn apply(now: &mut Terms, shown: &Terms, to: &Terms) {
    macro_rules! take {
        ($($field:ident),*) => { $(if to.$field != shown.$field { now.$field = to.$field.clone(); })* };
    }
    take!(title, account, minutes, every, first, best, allowed, priority, timezone, paused);
    // Guest by guest.
    let find = |list: &[Guest], g: &Guest| list.iter().find(|x| x.address.eq_ignore_ascii_case(&g.address)).cloned();
    now.guests.retain(|g| find(&shown.guests, g).is_none() || find(&to.guests, g).is_some());
    for g in to.guests.iter().filter(|g| find(&shown.guests, g).as_ref() != Some(*g)) {
        match now.guests.iter_mut().find(|x| x.address.eq_ignore_ascii_case(&g.address)) {
            Some(there) => *there = g.clone(),
            None => now.guests.push(g.clone()),
        }
    }
}

/// What the dialog names: who would see what, and from where.
fn seen(t: &Terms) -> (&str, Account, BTreeMap<String, &str>) {
    (&t.title, t.account, t.guests.iter().map(|g| (g.address.to_lowercase(), g.name.as_str())).collect())
}

fn dto(uid: &str, terms: Terms) -> MeetingDto {
    let hours = |h: &Hours| HoursDto { day: h.day, from: time(h.from), to: time(h.to) };
    MeetingDto {
        uid: uid.to_owned(),
        confirmed: terms.is_confirmed(),
        sends: false,
        weeks: Vec::new(),
        guests: terms
            .guests
            .iter()
            .map(|g| GuestDto { address: g.address.clone(), name: g.name.clone(), optional: g.optional })
            .collect(),
        account: terms.account.as_str().to_owned(),
        minutes: terms.minutes,
        every: terms.every,
        first: terms.first.to_string(),
        best_day: terms.best.day,
        best_at: time(terms.best.at),
        allowed: terms.allowed.iter().map(hours).collect(),
        priority: terms.priority,
        timezone: terms.timezone.clone(),
        paused: terms.paused,
        title: terms.title,
    }
}

/// Those not ended, with the weeks from this one on.
pub(crate) fn list(v: &Vault, now: Timestamp) -> Res<Vec<MeetingDto>> {
    let snap = v.snapshot_shared().map_err(err)?;
    let weeks = v.standing_weeks().map_err(err)?;
    let mut out = Vec::new();
    for s in v.standings().map_err(err)? {
        let Some(terms) = s.terms().filter(|_| !s.is_ended()) else { continue };
        let Some(tz) = terms.tz() else { continue };
        let this = monday(tz.to_datetime(now).date());
        let mut shown = Vec::new();
        for w in weeks.iter().filter(|w| w.standing == s.uid && w.monday >= this) {
            let event = match snap.get(&w.event) {
                Some(Item::Event(e)) => Some(e.start),
                _ => None,
            };
            let mut dto = WeekDto { event: w.event.clone(), monday: w.monday.to_string(), ..WeekDto::default() };
            match w.week.fate {
                Fate::Placed(at) => {
                    let start = event.unwrap_or(at);
                    dto.start = Some(start.to_string());
                    let question = v.standing_question(&w.event).map_err(err)?.filter(|_| start > now);
                    dto.question = question.map(|r| match r {
                        Reason::Declined => "declined",
                        Reason::Conflict => "conflict",
                    });
                }
                Fate::Skipped(why) => {
                    dto.skipped = Some(match why {
                        Why::NoSlot => "no_slot",
                        Why::TooOften => "too_often",
                        Why::Removed => "removed",
                        Why::Asked => "asked",
                    });
                    // What the user did themselves is no news.
                    dto.news = !w.week.told && matches!(why, Why::NoSlot | Why::TooOften);
                }
            }
            shown.push(dto);
        }
        let sends = v.sends_standing(&terms).map_err(err)?;
        out.push(MeetingDto { sends, weeks: shown, ..dto(&s.uid, terms) });
    }
    out.sort_by(|a, b| (&a.title, &a.uid).cmp(&(&b.title, &b.uid)));
    Ok(out)
}

/// `shown`: the rule as the page opened it; only what differs from it is changed. `confirm`: the
/// user has just agreed to what the dialog said about `item`. Without that nothing is saved that
/// would show somebody something new, or from another calendar.
pub(crate) fn save(v: &mut Vault, item: &MeetingDto, shown: Option<&MeetingDto>, confirm: bool) -> Res<Saved> {
    let wanted = read(v, item)?;
    let uid = Some(item.uid.as_str()).filter(|u| !u.is_empty());
    let before = match uid {
        None => None,
        Some(uid) => {
            let there = v.standings().map_err(err)?.into_iter().find(|s| s.uid == uid && !s.is_ended());
            Some(there.and_then(|s| s.terms()).ok_or_else(|| t!("meeting.gone"))?)
        }
    };
    let mut terms = match (&before, shown) {
        (Some(before), Some(shown)) => {
            let mut now = before.clone();
            apply(&mut now, &read_shown(v, shown, before)?, &wanted);
            now
        }
        (Some(_), None) => return Err("save_meeting: `shown` is missing".into()),
        (None, _) => wanted.clone(),
    };
    check(v, &terms)?;
    // The names go to everybody as well. And somebody taken out meanwhile does not come back
    // without a word, although they were confirmed once.
    let newly = before.as_ref().is_some_and(|b| {
        let (_, _, names) = seen(b);
        seen(&terms).2.iter().any(|(a, name)| names.get(a) != Some(name))
    });
    // Agreed to exactly what would be sent, not to what the page showed before another change.
    if confirm && seen(&terms) == seen(&wanted) {
        // Which calendar that is, only a device that reaches it can say.
        terms.confirmed = Some(v.confirm_standing(&terms).map_err(err)?.ok_or_else(|| t!("meeting.notReached"))?);
    } else if confirm || newly || !terms.is_confirmed() {
        let uid = uid.unwrap_or_default();
        let shown = before.map(|b| Box::new(dto(uid, b)));
        return Ok(Saved::Confirm { item: Box::new(dto(uid, terms)), shown });
    }
    Ok(Saved::Saved(v.save_standing(uid, &terms).map_err(err)?))
}

/// The calendar it was in may be gone by now: then that is no change of the user's.
fn read_shown(v: &Vault, shown: &MeetingDto, now: &Terms) -> Res<Terms> {
    if account_of(v, &shown.account).is_ok() {
        return read(v, shown);
    }
    let known = MeetingDto { account: now.account.as_str().to_owned(), ..shown.clone() };
    read(v, &known)
}

pub(crate) fn answer(v: &mut Vault, event: &str, reply: &str, now: Timestamp) -> Res<()> {
    let reply = match reply {
        "told" => Reply::Told,
        "stay" => Reply::Stay,
        "skip" => Reply::Skip,
        other => return Err(format!("unknown answer: {other}")),
    };
    v.answer_standing(event, reply, now).map_err(err)
}

#[tauri::command(async)]
pub(crate) fn meetings(state: State<AppState>) -> Res<Vec<MeetingDto>> {
    with_vault_wait(&state, |v| list(v, Timestamp::now()))
}

#[tauri::command(async)]
pub(crate) fn save_meeting(
    state: State<AppState>,
    item: MeetingDto,
    shown: Option<MeetingDto>,
    confirm: bool,
) -> Res<Saved> {
    with_vault_wait(&state, |v| save(v, &item, shown.as_ref(), confirm))
}

#[tauri::command(async)]
pub(crate) fn end_meeting(state: State<AppState>, uid: String) -> Res<()> {
    with_vault_wait(&state, |v| v.end_standing(&uid).map_err(err))
}

#[tauri::command(async)]
pub(crate) fn answer_meeting(state: State<AppState>, event: String, reply: String) -> Res<()> {
    with_vault_wait(&state, |v| answer(v, &event, &reply, Timestamp::now()))
}

/// Lets Kaboome look up when guests are free. Google asks for one more permission first.
/// Returns whether it is on now.
#[tauri::command]
pub(crate) async fn enable_free_busy(app: tauri::AppHandle, state: State<'_, AppState>, account: String) -> Res<bool> {
    let name = account.clone();
    let on = on_vault(&state, move |v| {
        let a = account_of(v, &name)?;
        kaboome_google::device::enable_free_busy(v, a).map_err(err)
    })
    .await?;
    if on {
        return Ok(true);
    }
    sign_in(app, &state, account.clone(), kaboome_google::device::extras_with_free_busy).await?;
    on_vault(&state, move |v| {
        let a = account_of(v, &account)?;
        kaboome_google::device::enable_free_busy(v, a).map_err(err)
    })
    .await
}

#[tauri::command]
pub(crate) async fn disable_free_busy(state: State<'_, AppState>, account: String) -> Res<()> {
    on_vault(&state, move |v| {
        let a = account_of(v, &account)?;
        v.ask_when_guests_are_free(a, false).map_err(err)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::temp_vault;
    use serde_json::json;

    fn item() -> serde_json::Value {
        json!({
            "uid": "", "title": "One-on-one", "guests": [{ "address": "mailto:kim@x.org" }], "account": "private",
            "minutes": 30, "every": 1, "first": "2031-01-06", "best_day": 1, "best_at": "14:00",
            "allowed": [{ "day": 0, "from": "09:00", "to": "16:00" }, { "day": 1, "from": "09:00", "to": "24:00" }],
            "priority": 5, "timezone": "Europe/Berlin", "paused": false,
            // Not the page's to say.
            "confirmed": true, "sends": true,
        })
    }

    fn with(mut v: serde_json::Value, key: &str, to: serde_json::Value) -> MeetingDto {
        v[key] = to;
        serde_json::from_value(v).unwrap()
    }

    /// A folder whose private calendar is a simulated one.
    fn reached(name: &str) -> (crate::tests::TempDir, Vault) {
        let (dir, v) = temp_vault(name);
        v.set_meta("google", format!("mock:{}", dir.path().join("g.cbor").display()).as_bytes()).unwrap();
        (dir, v)
    }

    fn saved(r: Res<Saved>) -> String {
        match r {
            Ok(Saved::Saved(uid)) => uid,
            other => panic!("not saved: {other:?}"),
        }
    }
    fn asks(r: Res<Saved>) -> MeetingDto {
        match r {
            Ok(Saved::Confirm { item, .. }) => *item,
            other => panic!("not asked: {other:?}"),
        }
    }
    fn guests(m: &MeetingDto) -> Vec<&str> {
        m.guests.iter().map(|g| g.address.as_str()).collect()
    }
    fn now() -> Timestamp {
        "2031-01-01T08:00:00Z".parse().unwrap()
    }

    #[test]
    fn nothing_new_is_shown_to_anybody_without_asking() {
        let (_dir, mut v) = reached("meeting-confirm");
        let new: MeetingDto = serde_json::from_value(item()).unwrap();
        asks(save(&mut v, &new, None, false));
        assert!(list(&v, now()).unwrap().is_empty(), "not even kept");
        let uid = saved(save(&mut v, &new, None, true));
        let shown = list(&v, now()).unwrap().remove(0);
        assert!(shown.confirmed && shown.sends);
        assert_eq!((shown.best_at.as_str(), shown.allowed[1].to.as_str()), ("14:00", "24:00"));
        assert_eq!(guests(&shown), ["kim@x.org"]);

        // Times are nobody's business but the user's.
        let later = MeetingDto { best_at: "10:15".into(), ..shown.clone() };
        assert_eq!(saved(save(&mut v, &later, Some(&shown), false)), uid);
        let mut two = shown.clone();
        two.guests.push(GuestDto { address: "lou@y.de".into(), name: String::new(), optional: true });
        let mut renamed = shown.clone();
        renamed.guests[0].name = "Kim (landlord)".into();
        let titled = MeetingDto { title: "Budget".into(), ..shown.clone() };
        for (what, changed) in [("guest", &two), ("name", &renamed), ("title", &titled)] {
            asks(save(&mut v, changed, Some(&shown), false));
            let kept = list(&v, now()).unwrap().remove(0);
            assert_eq!(
                (kept.title.as_str(), guests(&kept), kept.guests[0].name.as_str()),
                ("One-on-one", vec!["kim@x.org"], ""),
                "{what}"
            );
        }
        v.end_standing(&uid).unwrap();
        assert!(list(&v, now()).unwrap().is_empty());
        assert_eq!(save(&mut v, &later, Some(&shown), false).unwrap_err(), t!("meeting.gone"));
    }

    /// The page was open while another device changed the rule.
    #[test]
    fn a_page_opened_before_takes_back_nothing_another_device_changed() {
        let (_dir, mut v) = reached("meeting-stale");
        let mut first: MeetingDto = serde_json::from_value(item()).unwrap();
        first.guests.push(GuestDto { address: "max@z.org".into(), name: String::new(), optional: false });
        saved(save(&mut v, &first, None, true));
        let opened = list(&v, now()).unwrap().remove(0);
        // There: Lou comes, Max goes, paused, longer.
        let mut there = MeetingDto { paused: true, minutes: 45, ..opened.clone() };
        there.guests[1] = GuestDto { address: "lou@y.de".into(), name: "Lou".into(), optional: false };
        saved(save(&mut v, &there, Some(&opened), true));

        let here = MeetingDto { best_at: "10:15".into(), ..opened.clone() };
        saved(save(&mut v, &here, Some(&opened), false));
        let kept = list(&v, now()).unwrap().remove(0);
        assert_eq!(guests(&kept), ["kim@x.org", "lou@y.de"]);
        assert_eq!((kept.paused, kept.minutes, kept.best_at.as_str()), (true, 45, "10:15"));

        // Lou is taken out there, which asks nobody, and made optional in a page still open.
        let with_lou = kept;
        let mut without = with_lou.clone();
        without.guests.pop();
        saved(save(&mut v, &without, Some(&with_lou), false));
        let mut optional = with_lou.clone();
        optional.guests[1].optional = true;
        assert_eq!(guests(&asks(save(&mut v, &optional, Some(&with_lou), false))), ["kim@x.org", "lou@y.de"]);
        saved(save(&mut v, &with_lou, Some(&without), true));

        // A guest more here: the question is about everybody who would be invited, and the yes to
        // the list without Lou does not count for it.
        let mut more = opened.clone();
        more.guests.push(GuestDto { address: "pat@w.org".into(), name: String::new(), optional: false });
        for confirm in [false, true] {
            let asked = asks(save(&mut v, &more, Some(&opened), confirm));
            assert_eq!(guests(&asked), ["kim@x.org", "lou@y.de", "pat@w.org"]);
            assert_eq!(guests(&list(&v, now()).unwrap()[0]).len(), 2);
        }
        let Ok(Saved::Confirm { item, shown }) = save(&mut v, &more, Some(&opened), false) else { panic!() };
        saved(save(&mut v, &item, shown.as_deref(), true));
        let kept = list(&v, now()).unwrap().remove(0);
        assert_eq!((guests(&kept).len(), kept.paused, kept.confirmed), (3, true, true));
    }

    #[test]
    fn a_device_that_does_not_reach_the_calendar_cannot_confirm() {
        let (_dir, mut v) = temp_vault("meeting-reach");
        let new: MeetingDto = serde_json::from_value(item()).unwrap();
        assert_eq!(save(&mut v, &new, None, true).unwrap_err(), t!("meeting.notReached"));
    }

    #[test]
    fn what_cannot_work_is_named() {
        let (_dir, mut v) = reached("meeting-check");
        for (key, to, why) in [
            ("title", json!(" "), "app.titleMissing"),
            ("guests", json!([]), "meeting.badGuests"),
            ("guests", json!([{ "address": "kim@x.org", "optional": true }]), "meeting.badGuests"),
            ("minutes", json!(0), "meeting.badLength"),
            ("every", json!(3), "meeting.badLength"),
            ("allowed", json!([]), "meeting.badHours"),
            ("allowed", json!([{ "day": 1, "from": "16:00", "to": "09:00" }]), "meeting.badHours"),
            ("best_at", json!("25:00"), "meeting.badHours"),
            ("best_at", json!("99999:99"), "meeting.badHours"),
        ] {
            assert_eq!(
                save(&mut v, &with(item(), key, to), None, true).unwrap_err(),
                kaboome_core::i18n::tr(why, &[]),
                "{key}"
            );
        }
    }
}
