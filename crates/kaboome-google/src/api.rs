//! `CalendarApi` against the real Google Calendar API v3.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use kaboome_core::google::{ApiError, Cal, CalendarApi, CalendarChoice, Page, RemoteEvent};
use kaboome_core::model::{Account, Attendee};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::http::url_encode;
use kaboome_core::i18n::account_name;
use kaboome_core::t;

use crate::oauth::{self, AccessToken, Client};

const BASE: &str = "https://www.googleapis.com/calendar/v3";
const DATA_CALENDAR_MARKER: &str = "kaboome-data-v1";

pub struct Session {
    refresh_token: Zeroizing<String>,
    access: Option<AccessToken>,
}

impl Session {
    pub fn new(refresh_token: Zeroizing<String>) -> Self {
        Session { refresh_token, access: None }
    }
}

/// One Kaboome calendar backed by one Google login.
pub struct GoogleCalendar {
    agent: ureq::Agent,
    client: Client,
    account: Account,
    session: Option<Session>,
    /// The hidden data calendar (private account only).
    data_calendar: String,
    /// Which Google calendar stands for the account. `None`: "primary".
    /// Empty: none chosen yet (the account is then treated as not reachable).
    calendar: Option<String>,
    tz: TimeZone,
    /// Where the login is stored: an expired grant is marked next to it.
    token_path: Option<std::path::PathBuf>,
}

enum Method {
    Get,
    Post,
    Patch,
    Delete,
}

impl GoogleCalendar {
    /// Without a session the account is treated as not signed in.
    pub fn new(client: Client, account: Account, session: Option<Session>, tz: TimeZone) -> Self {
        GoogleCalendar {
            agent: crate::http::agent(),
            client,
            account,
            session,
            data_calendar: String::new(),
            calendar: None,
            tz,
            token_path: None,
        }
    }

    /// The file the login comes from, to mark it when Google rejects it.
    pub fn set_token_path(&mut self, path: std::path::PathBuf) {
        self.token_path = Some(path);
    }

    /// Uses another of the account's calendars instead of its primary one.
    pub fn bind(&mut self, calendar: String) {
        self.calendar = Some(calendar);
    }

    /// The data calendar this login reaches (private account only).
    pub fn set_data_calendar(&mut self, id: String) {
        self.data_calendar = id;
    }

    /// The account's e-mail address (the ID of its primary calendar). Uses the
    /// calendar list, which the `calendar.calendarlist` scope covers.
    pub fn whoami(&mut self) -> Result<String, ApiError> {
        let v = self.call(Method::Get, &format!("{BASE}/users/me/calendarList/primary"), &[], None, None)?;
        v["id"].as_str().map(str::to_owned).ok_or_else(|| ApiError::Other(t!("google.noCalendarId")))
    }

    /// Finds the hidden data calendar in this (private) account or creates it.
    pub fn ensure_data_calendar(&mut self) -> Result<String, ApiError> {
        let mut page_token: Option<String> = None;
        loop {
            let mut q = vec![("showHidden", "true".to_owned())];
            if let Some(t) = &page_token {
                q.push(("pageToken", t.clone()));
            }
            let v = self.call(Method::Get, &format!("{BASE}/users/me/calendarList"), &q, None, None)?;
            for c in v["items"].as_array().into_iter().flatten() {
                if c["description"].as_str() == Some(DATA_CALENDAR_MARKER) {
                    let id = c["id"].as_str().unwrap_or_default().to_owned();
                    self.data_calendar.clone_from(&id);
                    return Ok(id);
                }
            }
            match v["nextPageToken"].as_str() {
                Some(t) => page_token = Some(t.to_owned()),
                None => break,
            }
        }
        let body = json!({ "summary": "Kaboome", "description": DATA_CALENDAR_MARKER, "timeZone": "UTC" });
        let created = self.call(Method::Post, &format!("{BASE}/calendars"), &[], None, Some(body))?;
        let id = created["id"].as_str().ok_or_else(|| ApiError::Other(t!("google.calendarWithoutId")))?.to_owned();
        // Hide it from the Google UI. Not critical if it fails.
        let _ = self.call(
            Method::Patch,
            &format!("{BASE}/users/me/calendarList/{}", url_encode(&id)),
            &[],
            None,
            Some(json!({ "hidden": true, "selected": false })),
        );
        self.data_calendar.clone_from(&id);
        Ok(id)
    }

    fn target(&self, cal: Cal) -> Result<String, ApiError> {
        if cal.account() != self.account || (cal == Cal::Data && self.data_calendar.is_empty()) {
            return Err(ApiError::Other(t!("google.notSignedIn", account = account_name(cal.account()))));
        }
        Ok(match cal {
            Cal::Primary(_) => self.calendar.clone().unwrap_or_else(|| "primary".to_owned()),
            Cal::Data => self.data_calendar.clone(),
        })
    }

    fn events_url(&self, cal: Cal) -> Result<String, ApiError> {
        Ok(format!("{BASE}/calendars/{}/events", url_encode(&self.target(cal)?)))
    }

    fn token(&mut self) -> Result<String, ApiError> {
        let account = self.account;
        let session = self
            .session
            .as_mut()
            .ok_or_else(|| ApiError::Other(t!("google.notSignedIn", account = account_name(account))))?;
        if session.access.as_ref().is_none_or(|a| a.expires <= Instant::now()) {
            let token_path = self.token_path.as_deref();
            session.access = Some(oauth::refresh(&self.agent, &self.client, &session.refresh_token).map_err(|e| {
                if e.is_expired()
                    && let Some(p) = token_path
                {
                    oauth::note_expired(p);
                }
                ApiError::Other(format!("{}: {e}", account_name(account)))
            })?);
        }
        Ok(session.access.as_ref().expect("just set").token.to_string())
    }

    /// One API call with retries for rate limits and server errors.
    fn call(
        &mut self,
        method: Method,
        url: &str,
        query: &[(&str, String)],
        if_match: Option<&str>,
        body: Option<Value>,
    ) -> Result<Value, ApiError> {
        let mut delay = Duration::from_secs(1);
        let mut refreshed = false;
        for attempt in 0..6 {
            let token = Zeroizing::new(format!("Bearer {}", self.token()?));
            let mut full = url.to_owned();
            for (i, (k, v)) in query.iter().enumerate() {
                full.push(if i == 0 { '?' } else { '&' });
                full.push_str(&format!("{k}={}", url_encode(v)));
            }
            let result = match (&method, &body) {
                (Method::Get, _) => with(self.agent.get(&full), &token, if_match).call(),
                (Method::Delete, _) => with(self.agent.delete(&full), &token, if_match).call(),
                (Method::Post, Some(b)) => with(self.agent.post(&full), &token, if_match).send_json(b),
                (Method::Patch, Some(b)) => with(self.agent.patch(&full), &token, if_match).send_json(b),
                (Method::Post | Method::Patch, None) => unreachable!("POST/PATCH always has a body"),
            };
            let mut resp = result.map_err(|e| ApiError::Other(t!("google.network", error = e)))?;
            let status = resp.status().as_u16();
            let text =
                crate::http::read_body(&mut resp).map_err(|e| ApiError::Other(t!("google.network", error = e)))?;
            let json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            if (200..=299).contains(&status) && json.is_null() && !text.trim().is_empty() {
                return Err(ApiError::Other(t!("google.badResponse")));
            }
            let reason = json["error"]["errors"][0]["reason"].as_str().unwrap_or_default().to_owned();
            match status {
                200..=299 => return Ok(json),
                401 if !refreshed => {
                    refreshed = true;
                    self.session.iter_mut().for_each(|s| s.access = None);
                    continue;
                }
                404 => return Err(ApiError::NotFound),
                409 => return Err(ApiError::Conflict),
                410 => return Err(ApiError::Gone),
                412 => return Err(ApiError::PreconditionFailed),
                403 | 429 | 500..=599 if attempt < 5 && !refused(status, &reason) => {
                    std::thread::sleep(delay);
                    delay *= 2;
                }
                _ => {
                    let msg = json["error"]["message"].as_str().map_or_else(|| t!("google.noMessage"), str::to_owned);
                    let msg = t!("google.error", status = status, reason = reason, message = msg);
                    return Err(if refused(status, &reason) { ApiError::Refused(msg) } else { ApiError::Other(msg) });
                }
            }
        }
        Err(ApiError::Other(t!("google.keepsFailing")))
    }

    fn to_json(&self, ev: &RemoteEvent, insert: bool) -> Value {
        let mut v = json!({
            "summary": ev.summary,
            "description": ev.description,
            "location": ev.location,
            "start": self.when(ev.start, ev.all_day),
            "end": self.when(ev.end, ev.all_day),
            "transparency": if ev.busy { "opaque" } else { "transparent" },
            "status": "confirmed",
        });
        if !ev.private.is_empty() {
            v["extendedProperties"] = json!({ "private": ev.private });
        }
        if ev.invite {
            // The answers Kaboome read back go along, so a change keeps them.
            let guests: Vec<Value> = ev
                .attendees
                .iter()
                .map(|a| {
                    let status = match a.status.as_str() {
                        "ACCEPTED" => "accepted",
                        "DECLINED" => "declined",
                        "TENTATIVE" => "tentative",
                        _ => "needsAction",
                    };
                    let mut g = json!({
                        "email": a.address.trim_start_matches("mailto:"),
                        "optional": a.optional,
                        "responseStatus": status,
                    });
                    if !a.name.is_empty() {
                        g["displayName"] = json!(a.name);
                    }
                    g
                })
                .collect();
            v["attendees"] = json!(guests);
            v["guestsCanModify"] = json!(false);
            v["guestsCanInviteOthers"] = json!(false);
        }
        if insert {
            // Only Kaboome's own events are ever inserted: whoever else may read the
            // calendar sees busy, also for an invitation (its guests get it anyway).
            v["id"] = json!(ev.id);
            v["visibility"] = json!("private");
            if !ev.invite {
                v["reminders"] = json!({ "useDefault": false, "overrides": [] });
            }
        }
        v
    }

    fn when(&self, t: Timestamp, all_day: bool) -> Value {
        if all_day {
            json!({ "date": t.to_zoned_datetime(self.tz.clone()).date().to_string() })
        } else {
            json!({ "dateTime": t.to_string() })
        }
    }

    fn parse_event(&self, v: &Value) -> Result<RemoteEvent, ApiError> {
        let id = v["id"].as_str().ok_or_else(|| ApiError::Other(t!("google.eventWithoutId")))?.to_owned();
        let (start, all_day) = self.parse_when(&v["start"]).unwrap_or((Timestamp::UNIX_EPOCH, false));
        let (end, _) = self.parse_when(&v["end"]).unwrap_or((start, all_day));
        let mut ev = RemoteEvent::new(id, start, end);
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
        ev.etag = s("etag");
        ev.cancelled = v["status"].as_str() == Some("cancelled");
        (ev.summary, ev.description, ev.location) = (s("summary"), s("description"), s("location"));
        ev.all_day = all_day;
        ev.busy = v["transparency"].as_str() != Some("transparent");
        ev.organizer = v["organizer"]["email"].as_str().map(|e| format!("mailto:{e}"));
        ev.attendees = v["attendees"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                let email = a["email"].as_str()?;
                Some(Attendee {
                    address: format!("mailto:{email}"),
                    name: a["displayName"].as_str().unwrap_or_default().to_owned(),
                    status: match a["responseStatus"].as_str() {
                        Some("accepted") => "ACCEPTED",
                        Some("declined") => "DECLINED",
                        Some("tentative") => "TENTATIVE",
                        Some("needsAction") => "NEEDS-ACTION",
                        _ => "",
                    }
                    .to_owned(),
                    resource: a["resource"].as_bool().unwrap_or(false),
                    optional: a["optional"].as_bool().unwrap_or(false),
                    tag: String::new(),
                })
            })
            .collect();
        let data = &v["conferenceData"];
        ev.dial_in.id = data["conferenceId"].as_str().map(str::to_owned);
        for point in data["entryPoints"].as_array().into_iter().flatten() {
            if point["entryPointType"] == "phone"
                && let Some(number) = point["uri"].as_str().and_then(|s| s.strip_prefix("tel:"))
            {
                let mut line = number.to_owned();
                if let Some(pin) = point["pin"].as_str().or(point["accessCode"].as_str()) {
                    line.push_str(&format!(" · {pin}"));
                }
                ev.dial_in.phones.push(line);
            }
        }
        ev.ical_uid = v["iCalUID"].as_str().map(str::to_owned);
        ev.conference = v["hangoutLink"].as_str().map(str::to_owned).or_else(|| {
            v["conferenceData"]["entryPoints"]
                .as_array()?
                .iter()
                .find(|p| p["entryPointType"].as_str() == Some("video"))?["uri"]
                .as_str()
                .map(str::to_owned)
        });
        ev.link = v["htmlLink"].as_str().map(str::to_owned);
        // Own events have no organizer entry or one with self=true.
        ev.organizer_self = v["organizer"]["self"].as_bool().unwrap_or(v["organizer"].is_null());
        ev.editable = ev.organizer_self || v["guestsCanModify"].as_bool().unwrap_or(false);
        let own = v["attendees"].as_array().into_iter().flatten().find(|a| a["self"].as_bool() == Some(true));
        let answer = own.filter(|_| !ev.organizer_self).and_then(|a| a["responseStatus"].as_str());
        (ev.declined, ev.accepted) = (answer == Some("declined"), answer == Some("accepted"));
        if let Some(p) = v["extendedProperties"]["private"].as_object() {
            ev.private =
                p.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_owned()))).collect::<BTreeMap<_, _>>();
        }
        ev.updated = v["updated"].as_str().and_then(|u| u.parse().ok()).unwrap_or(Timestamp::UNIX_EPOCH);
        Ok(ev)
    }

    fn parse_when(&self, v: &Value) -> Option<(Timestamp, bool)> {
        if let Some(dt) = v["dateTime"].as_str() {
            return dt.parse().ok().map(|t| (t, false));
        }
        let d: Date = v["date"].as_str()?.parse().ok()?;
        Some((d.to_zoned_datetime(self.tz.clone()).ok()?.timestamp(), true))
    }
}

fn with<B>(req: ureq::RequestBuilder<B>, token: &str, if_match: Option<&str>) -> ureq::RequestBuilder<B> {
    let req = req.header("Authorization", token);
    match if_match {
        Some(etag) => req.header("If-Match", etag),
        None => req,
    }
}

impl CalendarApi for GoogleCalendar {
    fn connected(&self, account: Account) -> bool {
        account == self.account && self.session.is_some() && self.calendar.as_deref() != Some("")
    }

    /// Calendars the user may write to (blockers need that), without Kaboome's own.
    fn calendars(&mut self, _account: Account) -> Result<Vec<CalendarChoice>, ApiError> {
        let mut out = Vec::new();
        let mut page_token: Option<String> = None;
        loop {
            let mut q = vec![("minAccessRole", "writer".to_owned())];
            if let Some(t) = &page_token {
                q.push(("pageToken", t.clone()));
            }
            let v = self.call(Method::Get, &format!("{BASE}/users/me/calendarList"), &q, None, None)?;
            for c in v["items"].as_array().into_iter().flatten() {
                if c["description"].as_str() == Some(DATA_CALENDAR_MARKER) {
                    continue;
                }
                let name = c["summaryOverride"].as_str().or(c["summary"].as_str()).unwrap_or_default();
                out.push(CalendarChoice {
                    id: c["id"].as_str().unwrap_or_default().to_owned(),
                    name: name.to_owned(),
                    primary: c["primary"].as_bool().unwrap_or(false),
                });
            }
            match v["nextPageToken"].as_str() {
                Some(t) => page_token = Some(t.to_owned()),
                None => break,
            }
        }
        out.sort_by_key(|c| (!c.primary, c.name.to_lowercase()));
        Ok(out)
    }

    /// All calendars in the user's list, also those shared with them read-only
    /// or as free/busy only, without Kaboome's own.
    fn readable_calendars(&mut self, _account: Account) -> Result<Vec<CalendarChoice>, ApiError> {
        let mut out = Vec::new();
        let mut page_token: Option<String> = None;
        loop {
            let mut q = vec![("minAccessRole", "freeBusyReader".to_owned())];
            if let Some(t) = &page_token {
                q.push(("pageToken", t.clone()));
            }
            let v = self.call(Method::Get, &format!("{BASE}/users/me/calendarList"), &q, None, None)?;
            for c in v["items"].as_array().into_iter().flatten() {
                if c["description"].as_str() == Some(DATA_CALENDAR_MARKER) {
                    continue;
                }
                let name = c["summaryOverride"].as_str().or(c["summary"].as_str()).unwrap_or_default();
                out.push(CalendarChoice {
                    id: c["id"].as_str().unwrap_or_default().to_owned(),
                    name: name.to_owned(),
                    primary: c["primary"].as_bool().unwrap_or(false),
                });
            }
            match v["nextPageToken"].as_str() {
                Some(t) => page_token = Some(t.to_owned()),
                None => break,
            }
        }
        out.sort_by_key(|c| (!c.primary, c.name.to_lowercase()));
        Ok(out)
    }

    fn read_window(
        &mut self,
        _account: Account,
        calendar: &str,
        from: Timestamp,
        to: Timestamp,
    ) -> Result<Vec<RemoteEvent>, ApiError> {
        let url = format!("{BASE}/calendars/{}/events", url_encode(calendar));
        let mut events = Vec::new();
        let mut page_token: Option<String> = None;
        loop {
            let mut q = vec![
                ("singleEvents", "true".to_owned()),
                ("orderBy", "startTime".to_owned()),
                ("maxResults", "2500".to_owned()),
                ("timeMin", from.to_string()),
                ("timeMax", to.to_string()),
            ];
            if let Some(t) = &page_token {
                q.push(("pageToken", t.clone()));
            }
            let v = self.call(Method::Get, &url, &q, None, None)?;
            // Free/busy only: entries without details still say when someone is busy.
            events.extend(v["items"].as_array().into_iter().flatten().filter_map(|i| self.parse_event(i).ok()));
            match v["nextPageToken"].as_str() {
                Some(t) => page_token = Some(t.to_owned()),
                None => return Ok(events),
            }
        }
    }

    fn list(&mut self, cal: Cal, sync_token: Option<&str>) -> Result<Page, ApiError> {
        let url = self.events_url(cal)?;
        let mut events = Vec::new();
        let mut page_token: Option<String> = None;
        loop {
            let mut q = vec![
                ("showDeleted", "true".to_owned()),
                ("singleEvents", "true".to_owned()),
                ("maxResults", "2500".to_owned()),
            ];
            if let Some(t) = sync_token {
                q.push(("syncToken", t.to_owned()));
            }
            if let Some(t) = &page_token {
                q.push(("pageToken", t.clone()));
            }
            let v = self.call(Method::Get, &url, &q, None, None)?;
            for item in v["items"].as_array().into_iter().flatten() {
                events.push(self.parse_event(item)?);
            }
            if let Some(t) = v["nextPageToken"].as_str() {
                page_token = Some(t.to_owned());
                continue;
            }
            let next = v["nextSyncToken"].as_str().ok_or_else(|| ApiError::Other(t!("google.noSyncToken")))?;
            return Ok(Page { events, next_sync_token: next.to_owned() });
        }
    }

    fn get(&mut self, cal: Cal, id: &str) -> Result<RemoteEvent, ApiError> {
        let url = self.events_url(cal)?;
        let v = self.call(Method::Get, &format!("{url}/{}", url_encode(id)), &[], None, None)?;
        self.parse_event(&v)
    }

    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Result<RemoteEvent, ApiError> {
        let url = self.events_url(cal)?;
        let body = self.to_json(ev, true);
        let q = [("sendUpdates", notify(ev.invite))];
        let v = self.call(Method::Post, &url, &q, None, Some(body))?;
        self.parse_event(&v)
    }

    /// PATCH, not PUT: fields Kaboome does not model (attendee responses,
    /// reminders, conference links …) stay untouched.
    fn update(&mut self, cal: Cal, ev: &RemoteEvent, if_match: &str) -> Result<RemoteEvent, ApiError> {
        let url = self.events_url(cal)?;
        let body = self.to_json(ev, false);
        let q = [("sendUpdates", notify(ev.invite))];
        let v = self.call(Method::Patch, &format!("{url}/{}", url_encode(&ev.id)), &q, Some(if_match), Some(body))?;
        self.parse_event(&v)
    }

    fn delete(&mut self, cal: Cal, id: &str, if_match: &str) -> Result<(), ApiError> {
        let url = self.events_url(cal)?;
        let q = [("sendUpdates", "none".to_owned())];
        match self.call(Method::Delete, &format!("{url}/{}", url_encode(id)), &q, Some(if_match), None) {
            // 410: already deleted.
            Ok(_) | Err(ApiError::Gone) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Deletes an invitation Kaboome sent and tells the guests (`sendUpdates=all`).
    fn cancel(&mut self, cal: Cal, id: &str, if_match: &str) -> Result<(), ApiError> {
        let url = self.events_url(cal)?;
        let q = [("sendUpdates", "all".to_owned())];
        match self.call(Method::Delete, &format!("{url}/{}", url_encode(id)), &q, Some(if_match), None) {
            Ok(_) | Err(ApiError::Gone) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Sets the user's own `responseStatus` to `declined`. The attendee list is
    /// patched as Google returned it, so nothing else about the guests changes.
    /// `sendUpdates=none`: the organizer sees the answer in the guest list, no mail.
    fn decline(&mut self, cal: Cal, id: &str, if_match: &str) -> Result<(), ApiError> {
        let url = format!("{}/{}", self.events_url(cal)?, url_encode(id));
        let cur = self.call(Method::Get, &url, &[], None, None)?;
        let body = decline_patch(&cur)?;
        let q = [("sendUpdates", "none".to_owned())];
        self.call(Method::Patch, &url, &q, Some(if_match), Some(body)).map(|_| ())
    }

    /// Google contacts and "other contacts" (People API). Needs `CONTACT_SCOPES`.
    fn contacts(&mut self, _account: Account) -> Result<Vec<kaboome_core::people::Contact>, ApiError> {
        let mut out = Vec::new();
        for (url, field, mask) in [
            (format!("{PEOPLE}/people/me/connections"), "connections", "personFields"),
            (format!("{PEOPLE}/otherContacts"), "otherContacts", "readMask"),
        ] {
            let mut page: Option<String> = None;
            for _ in 0..CONTACT_PAGES {
                let mut q = vec![(mask, "names,emailAddresses".to_owned()), ("pageSize", "1000".to_owned())];
                if let Some(t) = &page {
                    q.push(("pageToken", t.clone()));
                }
                let v = self.call(Method::Get, &url, &q, None, None)?;
                out.extend(people_of(&v[field]));
                match v["nextPageToken"].as_str() {
                    Some(t) => page = Some(t.to_owned()),
                    None => break,
                }
            }
        }
        Ok(out)
    }

    /// Needs `FREEBUSY_SCOPE`.
    fn guests_busy(
        &mut self,
        _account: Account,
        who: &[String],
        from: Timestamp,
        to: Timestamp,
    ) -> Result<Vec<(Timestamp, Timestamp)>, ApiError> {
        let mut out = Vec::new();
        for who in who.chunks(FREEBUSY_AT_ONCE) {
            let items: Vec<Value> = who.iter().map(|w| json!({ "id": w })).collect();
            let body = json!({ "timeMin": from.to_string(), "timeMax": to.to_string(), "items": items });
            out.extend(busy_of(&self.call(Method::Post, &format!("{BASE}/freeBusy"), &[], None, Some(body))?));
        }
        Ok(out)
    }
}

/// `freeBusy.query` takes at most this many calendars.
const FREEBUSY_AT_ONCE: usize = 50;

/// The busy times in an answer to `freeBusy.query`. Calendars with `errors` have none.
fn busy_of(v: &Value) -> Vec<(Timestamp, Timestamp)> {
    let time = |v: &Value| v.as_str()?.parse::<Timestamp>().ok();
    let calendars = v["calendars"].as_object().into_iter().flat_map(|c| c.values());
    calendars
        .flat_map(|c| c["busy"].as_array().into_iter().flatten())
        .filter_map(|b| Some((time(&b["start"])?, time(&b["end"])?)))
        .collect()
}

/// Whether the answer is a refusal, not a limit that passes (Google uses 403 for both).
fn refused(status: u16, reason: &str) -> bool {
    status == 403 && !reason.contains("ateLimit") && reason != "quotaExceeded"
}

/// `sendUpdates`: guests are told only about Kaboome's own invitations.
fn notify(invite: bool) -> String {
    (if invite { "all" } else { "none" }).to_owned()
}

/// People API.
const PEOPLE: &str = "https://people.googleapis.com/v1";
/// At most this many pages of 1000 per list: enough for suggestions.
const CONTACT_PAGES: usize = 5;

/// Entries of a People API list: one contact per address, with the display name.
fn people_of(list: &Value) -> Vec<kaboome_core::people::Contact> {
    let mut out = Vec::new();
    for p in list.as_array().into_iter().flatten() {
        let name = p["names"][0]["displayName"].as_str().unwrap_or_default().to_owned();
        for e in p["emailAddresses"].as_array().into_iter().flatten() {
            if let Some(email) = e["value"].as_str().and_then(kaboome_core::people::normalize_email) {
                out.push(kaboome_core::people::Contact { email, name: name.clone() });
            }
        }
    }
    out
}

/// The PATCH body that declines an invitation: all attendees as they are, the
/// signed-in user's entry with `responseStatus: declined`.
fn decline_patch(ev: &Value) -> Result<Value, ApiError> {
    let mut attendees = ev["attendees"].as_array().cloned().unwrap_or_default();
    let me = attendees
        .iter_mut()
        .find(|a| a["self"].as_bool() == Some(true))
        .ok_or_else(|| ApiError::Other(t!("api.notInvited")))?;
    me["responseStatus"] = json!("declined");
    Ok(json!({ "attendees": attendees }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rate_limit_is_no_refusal() {
        for reason in ["forbidden", "forbiddenForNonOrganizer", "requiredAccessLevel", ""] {
            assert!(refused(403, reason), "{reason}");
        }
        for reason in ["rateLimitExceeded", "userRateLimitExceeded", "quotaExceeded"] {
            assert!(!refused(403, reason), "{reason}");
        }
        assert!(!refused(429, "") && !refused(500, "") && !refused(401, ""));
    }

    #[test]
    fn contacts_are_read_one_per_address() {
        let v = json!([
            { "names": [{ "displayName": "Kim Lee" }], "emailAddresses": [{ "value": "Kim@X.de" }, { "value": "kim@work.example" }] },
            { "emailAddresses": [{ "value": "nobody" }] },
            { "names": [{ "displayName": "No address" }] }
        ]);
        let got: Vec<(String, String)> = people_of(&v).into_iter().map(|c| (c.email, c.name)).collect();
        assert_eq!(got, vec![("kim@x.de".into(), "Kim Lee".into()), ("kim@work.example".into(), "Kim Lee".into())]);
    }

    #[test]
    fn only_shared_busy_times_are_read() {
        let v = json!({ "calendars": {
            "kim@x.de": { "busy": [{ "start": "2026-11-17T13:00:00Z", "end": "2026-11-17T14:00:00+00:00" }] },
            "lou@y.de": { "errors": [{ "domain": "global", "reason": "notFound" }], "busy": [] }
        } });
        let t = |s: &str| s.parse::<Timestamp>().unwrap();
        assert_eq!(busy_of(&v), vec![(t("2026-11-17T13:00:00Z"), t("2026-11-17T14:00:00Z"))]);
        assert!(busy_of(&json!({})).is_empty());
    }

    fn api() -> GoogleCalendar {
        let client = Client::for_tests();
        let s = Some(Session::new(Zeroizing::new(String::new())));
        let mut g = GoogleCalendar::new(client, Account::PRIVATE, s, TimeZone::get("Europe/Berlin").unwrap());
        g.set_data_calendar("data".into());
        g
    }

    #[test]
    fn json_mapping_roundtrip() {
        let g = api();
        let mut ev = RemoteEvent::new(
            "abc12345".into(),
            "2026-11-02T09:00:00Z".parse().unwrap(),
            "2026-11-02T10:00:00Z".parse().unwrap(),
        );
        ev.summary = "Busy".into();
        ev.busy = false;
        ev.private.insert("kb".into(), "blocker".into());
        let mut v = g.to_json(&ev, true);
        v["etag"] = json!("\"1\"");
        let back = g.parse_event(&v).unwrap();
        assert_eq!((back.start, back.end, back.busy, back.summary.as_str()), (ev.start, ev.end, false, "Busy"));
        assert_eq!(back.marker(), Some("blocker"));
        assert_eq!(v["reminders"]["useDefault"], json!(false));

        // An invitation: its guests get it, others who read the calendar see busy.
        ev.invite = true;
        let v = g.to_json(&ev, true);
        assert_eq!(v["visibility"], json!("private"));
        assert!(v.get("reminders").is_none());
    }

    #[test]
    fn all_day_dates_use_the_local_day() {
        let g = api();
        let start = Date::constant(2026, 11, 2).to_zoned_datetime(g.tz.clone()).unwrap().timestamp();
        assert_eq!(g.when(start, true), json!({ "date": "2026-11-02" }));
        let (t, all_day) = g.parse_when(&json!({ "date": "2026-11-02" })).unwrap();
        assert_eq!((t, all_day), (start, true));
    }

    #[test]
    fn google_details_and_edit_rights_are_read() {
        let g = api();
        let v = json!({
            "id": "abc12345", "etag": "\"1\"", "summary": "Team sync",
            "start": { "dateTime": "2026-11-04T09:00:00Z" }, "end": { "dateTime": "2026-11-04T10:00:00Z" },
            "htmlLink": "https://www.google.com/calendar/event?eid=xyz",
            "organizer": { "email": "boss@company.example" },
            "conferenceData": { "entryPoints": [
                { "entryPointType": "phone", "uri": "tel:+49-30-1234" },
                { "entryPointType": "video", "uri": "https://meet.google.com/abc-defg-hij" } ] },
            "attendees": [
                { "email": "me@company.example", "self": true, "responseStatus": "accepted" },
                { "email": "jane@company.example", "displayName": "Jane Doe", "responseStatus": "tentative", "optional": true },
                { "email": "room@resource.calendar.google.com", "displayName": "Room 4.12", "resource": true, "responseStatus": "accepted" } ]
        });
        let ev = g.parse_event(&v).unwrap();
        assert_eq!(ev.conference.as_deref(), Some("https://meet.google.com/abc-defg-hij"));
        assert_eq!(ev.dial_in.phones, ["+49-30-1234"]);
        assert_eq!(ev.link.as_deref(), Some("https://www.google.com/calendar/event?eid=xyz"));
        assert_eq!(ev.attendees.len(), 3);
        assert_eq!(
            (ev.attendees[1].name.as_str(), ev.attendees[1].status.as_str(), ev.attendees[1].optional),
            ("Jane Doe", "TENTATIVE", true)
        );
        assert!(ev.attendees[2].resource);
        assert!(!ev.editable, "guest without guestsCanModify");

        let mut own = v.clone();
        own["organizer"] = json!({ "email": "me@company.example", "self": true });
        assert!(g.parse_event(&own).unwrap().editable, "Organisator");
        let mut guests = v.clone();
        guests["guestsCanModify"] = json!(true);
        assert!(g.parse_event(&guests).unwrap().editable, "guests may modify");
        let mut plain = v;
        plain.as_object_mut().unwrap().remove("organizer");
        plain["hangoutLink"] = json!("https://meet.google.com/xyz");
        let p = g.parse_event(&plain).unwrap();
        assert!(p.editable, "own event without an organizer entry");
        assert_eq!(p.conference.as_deref(), Some("https://meet.google.com/xyz"));
    }

    #[test]
    fn invitations_are_declined_not_deleted() {
        let g = api();
        let v = json!({
            "id": "abc12345", "etag": "\"1\"",
            "start": { "dateTime": "2026-11-04T09:00:00Z" }, "end": { "dateTime": "2026-11-04T10:00:00Z" },
            "organizer": { "email": "boss@company.example" },
            "attendees": [
                { "email": "boss@company.example", "organizer": true, "responseStatus": "accepted" },
                { "email": "me@company.example", "self": true, "responseStatus": "needsAction", "comment": "x" } ]
        });
        let ev = g.parse_event(&v).unwrap();
        assert!(!ev.organizer_self && !ev.declined);

        let patch = decline_patch(&v).unwrap();
        let a = patch["attendees"].as_array().unwrap();
        assert_eq!(a.len(), 2, "all guests stay");
        assert_eq!(a[0]["responseStatus"], json!("accepted"));
        assert_eq!((a[1]["responseStatus"].clone(), a[1]["comment"].clone()), (json!("declined"), json!("x")));
        assert_eq!(patch.as_object().unwrap().len(), 1, "only the guest list is patched");

        let mut after = v.clone();
        after["attendees"] = patch["attendees"].clone();
        assert!(g.parse_event(&after).unwrap().declined);

        let mut own = v;
        own["organizer"] = json!({ "email": "me@company.example", "self": true });
        assert!(g.parse_event(&own).unwrap().organizer_self);
        own.as_object_mut().unwrap().remove("attendees");
        assert!(decline_patch(&own).is_err(), "without an own guest entry there is nothing to decline");
    }

    #[test]
    fn cancelled_events_without_times_parse() {
        let g = api();
        let ev = g.parse_event(&json!({ "id": "abc12345", "status": "cancelled", "etag": "\"2\"" })).unwrap();
        assert!(ev.cancelled);
    }
}
