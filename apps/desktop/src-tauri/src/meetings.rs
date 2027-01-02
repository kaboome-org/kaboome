//! Meetings that schedule themselves (#277): the terms, their weeks and the user's answers.
//! Only the app has these commands. No tool and no MCP client can invite anybody.

use super::*;
use kaboome_core::standing::{Best, Fate, Guest, Hours, Reason, Reply, Terms, Why, monday};

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct GuestDto {
    address: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    optional: bool,
}

/// `HH:MM`; `to` may be 24:00.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct HoursDto {
    /// 0 is Monday.
    day: u8,
    from: String,
    to: String,
}

#[derive(Debug, Serialize, Deserialize)]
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

#[derive(Debug, Default, Serialize)]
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
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Saved {
    /// Nothing yet: provider or guests would see what the user has not agreed to.
    Confirm,
    Saved(String),
}

fn time(mins: u16) -> String {
    format!("{:02}:{:02}", mins / 60, mins % 60)
}

fn mins(time: &str) -> Res<u16> {
    let parts = time.split_once(':').and_then(|(h, m)| Some((h.parse::<u16>().ok()?, m.parse::<u16>().ok()?)));
    parts.filter(|(h, m)| *h <= 24 && *m < 60 && h * 60 + m <= 1440).map(|(h, m)| h * 60 + m).ok_or_else(|| t!("meeting.badHours"))
}

fn read(v: &Vault, item: &MeetingDto) -> Res<Terms> {
    let account = account_of(v, &item.account)?;
    if v.is_group(account).map_err(err)? {
        return Err(t!("meeting.noGroup"));
    }
    let hours = |h: &HoursDto| Ok(Hours { day: h.day, from: mins(&h.from)?, to: mins(&h.to)? });
    let terms = Terms {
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
    };
    use kaboome_core::standing::Fault;
    terms.check().map_err(|f| match f {
        Fault::Title => t!("app.titleMissing"),
        Fault::Guests => t!("meeting.badGuests"),
        Fault::Minutes | Fault::Every => t!("meeting.badLength"),
        Fault::Hours => t!("meeting.badHours"),
        Fault::TimeZone => t!("meeting.badZone", zone = item.timezone.clone()),
    })?;
    Ok(terms)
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
        let hours = |h: &Hours| HoursDto { day: h.day, from: time(h.from), to: time(h.to) };
        out.push(MeetingDto {
            confirmed: terms.is_confirmed(),
            sends: v.sends_standing(&terms).map_err(err)?,
            weeks: shown,
            uid: s.uid.clone(),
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
        });
    }
    out.sort_by(|a, b| (&a.title, &a.uid).cmp(&(&b.title, &b.uid)));
    Ok(out)
}

/// `confirm`: the user has just agreed to what the dialog said. Without that nothing is saved
/// that would show somebody something new, or from another calendar.
pub(crate) fn save(v: &mut Vault, item: &MeetingDto, confirm: bool) -> Res<Saved> {
    let mut terms = read(v, item)?;
    let uid = Some(item.uid.as_str()).filter(|u| !u.is_empty());
    let before = v.standings().map_err(err)?.into_iter().find(|s| Some(s.uid.as_str()) == uid);
    if uid.is_some() && before.as_ref().is_none_or(|s| s.is_ended()) {
        return Err(t!("meeting.gone"));
    }
    if confirm {
        // Which calendar that is, only a device that reaches it can say.
        terms.confirmed = Some(v.confirm_standing(&terms).map_err(err)?.ok_or_else(|| t!("meeting.notReached"))?);
    } else {
        terms.confirmed = before.and_then(|s| s.terms()).and_then(|t| t.confirmed);
        if !terms.is_confirmed() {
            return Ok(Saved::Confirm);
        }
    }
    Ok(Saved::Saved(v.save_standing(uid, &terms).map_err(err)?))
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
pub(crate) fn save_meeting(state: State<AppState>, item: MeetingDto, confirm: bool) -> Res<Saved> {
    with_vault_wait(&state, |v| save(v, &item, confirm))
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

    #[test]
    fn nothing_new_is_shown_to_anybody_without_asking() {
        let (_dir, mut v) = reached("meeting-confirm");
        let now: Timestamp = "2031-01-01T08:00:00Z".parse().unwrap();
        let new: MeetingDto = serde_json::from_value(item()).unwrap();
        assert_eq!(save(&mut v, &new, false), Ok(Saved::Confirm));
        assert!(list(&v, now).unwrap().is_empty(), "not even kept");
        let Ok(Saved::Saved(uid)) = save(&mut v, &new, true) else { panic!("saved") };
        let shown = list(&v, now).unwrap();
        assert!(shown[0].confirmed && shown[0].sends);
        assert_eq!((shown[0].best_at.as_str(), shown[0].allowed[1].to.as_str()), ("14:00", "24:00"));
        assert_eq!(shown[0].guests[0].address, "kim@x.org");

        let mut old = item();
        old["uid"] = json!(uid);
        // Times are nobody's business but the user's.
        assert_eq!(save(&mut v, &with(old.clone(), "best_at", json!("10:15")), false), Ok(Saved::Saved(uid.clone())));
        let two = json!([{ "address": "kim@x.org" }, { "address": "lou@y.de", "optional": true }]);
        for (key, to) in [("title", json!("Budget")), ("guests", two)] {
            assert_eq!(save(&mut v, &with(old.clone(), key, to), false), Ok(Saved::Confirm), "{key}");
        }
        assert_eq!(list(&v, now).unwrap()[0].title, "One-on-one");
        v.end_standing(&uid).unwrap();
        assert!(list(&v, now).unwrap().is_empty());
        assert_eq!(save(&mut v, &with(old, "best_at", json!("11:00")), false), Err(t!("meeting.gone")));
    }

    #[test]
    fn a_device_that_does_not_reach_the_calendar_cannot_confirm() {
        let (_dir, mut v) = temp_vault("meeting-reach");
        let new: MeetingDto = serde_json::from_value(item()).unwrap();
        assert_eq!(save(&mut v, &new, true), Err(t!("meeting.notReached")));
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
            assert_eq!(save(&mut v, &with(item(), key, to), true), Err(kaboome_core::i18n::tr(why, &[])), "{key}");
        }
    }
}
