//! `CalendarApi` for one Microsoft 365 / Outlook.com account via Microsoft Graph v1.0.
//!
//! The sync engine assumes Google's semantics; this adapter emulates them:
//!
//! * **Client-chosen IDs.** Graph assigns IDs itself. Kaboome's own events
//!   (they carry `private["kb"]`) store their Kaboome ID, their `private` map and
//!   (verbatim) their description in single-value extended properties and are
//!   exposed under the Kaboome ID. Kaboome ID → Graph ID is resolved through a
//!   map persisted in `state_path` (filled from listings), falling back to a
//!   `$filter` on the extended property.
//! * **Native IDs** are Graph's immutable IDs, reversibly re-encoded to
//!   `[A-Za-z0-9-_.@]` and prefixed with `M_`; Kaboome IDs are lowercase base32hex
//!   (`[0-9a-v]`), so the two never collide.
//! * **Tombstones.** Graph forgets deleted events. `get` of an unknown Kaboome ID
//!   returns a tombstone with etag [`TOMBSTONE_ETAG`]; `update` with that etag
//!   creates the event again ("update revives"); `insert` of an existing ID is a
//!   `Conflict`.
//! * **Deletions in a full listing.** Graph names none. A record of the data calendar that
//!   this device has seen in it before, and that neither the listing nor a search finds now,
//!   was deleted, as long as other known records are still there: a calendar made anew has
//!   another ID, and asking for the old one fails. Such a record comes as a tombstone, too.
//! * **Sync tokens** wrap the `@odata.deltaLink` of a `calendarView/delta` round
//!   over a window (primary: now −30 … +400 days; data calendar: around the dummy
//!   day 2000-01-01) plus the window start; a window that drifted by more than
//!   7 days restarts with a full listing (`Gone`).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use kaboome_core::google::{ApiError, Cal, CalendarApi, CalendarChoice, Page, RemoteEvent};
use kaboome_core::i18n::account_name;
use kaboome_core::model::{Account, Attendee};
use kaboome_core::t;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::http::url_encode;
use crate::msoauth::{self, MsClient};
use crate::oauth::AccessToken;

const GRAPH: &str = "https://graph.microsoft.com/v1.0";
/// Every URL a token is sent to (also `@odata.nextLink`/`deltaLink`) must start so.
const GRAPH_ORIGIN: &str = "https://graph.microsoft.com/";
/// Namespace of Kaboome's extended properties (fixed, random).
const NS: &str = "{6b0f3c52-8e1d-4a7b-9c26-d41e5f7a8b93}";
const P_KBID: &str = "kbid";
const P_PRIVATE: &str = "kbprivate";
const P_DESC: &str = "kbdesc";
const P_CALENDAR: &str = "kbcalendar";
const DATA_CALENDAR_MARKER: &str = "kaboome-data-v1";
/// The etag of a Kaboome event Graph does not know (any more).
pub const TOMBSTONE_ETAG: &str = "\"kaboome-deleted\"";
const NATIVE_PREFIX: &str = "M_";
/// Times in UTC, plain-text bodies, IDs that survive moves between folders.
const PREFER: &str =
    "outlook.timezone=\"UTC\", outlook.body-content-type=\"text\", IdType=\"ImmutableId\", odata.maxpagesize=200";
/// Addresses per `getSchedule`.
const SCHEDULES_AT_ONCE: usize = 20;
const PAST_DAYS: i64 = 30;
const FUTURE_DAYS: i64 = 400;
const MAX_DRIFT_DAYS: i64 = 7;
/// More unknown events than this in one delta: one windowed listing instead of single GETs.
const SINGLE_LOOKUPS: usize = 10;

fn prop(name: &str) -> String {
    format!("String {NS} Name {name}")
}

fn expand_props(names: &[&str]) -> String {
    let ids: Vec<String> = names.iter().map(|n| format!("id eq '{}'", prop(n))).collect();
    format!("singleValueExtendedProperties($filter={})", ids.join(" or "))
}

fn expand_event_props() -> String {
    expand_props(&[P_KBID, P_PRIVATE, P_DESC])
}

/// One listing of a window with Kaboome's extended properties. No `$select`:
/// Graph silently drops expanded extended properties from a `calendarView`
/// restricted with `$select=id`, which made Kaboome's own entries look native
/// (and come back into Kaboome as foreign "Blocked" events).
fn props_listing_url(cal_base: &str, (start, end): (Timestamp, Timestamp)) -> String {
    format!(
        "{cal_base}/calendarView?startDateTime={}&endDateTime={}&$top=500&$expand={}",
        url_encode(&start.to_string()),
        url_encode(&end.to_string()),
        url_encode(&expand_event_props()),
    )
}

/// What Kaboome stored in an event's extended properties.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Props {
    kbid: Option<String>,
    private: BTreeMap<String, String>,
    desc: Option<String>,
}

impl Props {
    fn own(&self) -> Option<&str> {
        self.kbid.as_deref().filter(|k| is_own_id(k))
    }
}

fn props_of(v: &Value) -> Props {
    let mut p = Props::default();
    for ep in v["singleValueExtendedProperties"].as_array().into_iter().flatten() {
        let (Some(id), Some(value)) = (ep["id"].as_str(), ep["value"].as_str()) else { continue };
        if id.eq_ignore_ascii_case(&prop(P_KBID)) {
            p.kbid = Some(value.to_owned());
        } else if id.eq_ignore_ascii_case(&prop(P_PRIVATE)) {
            p.private = serde_json::from_str(value).unwrap_or_default();
        } else if id.eq_ignore_ascii_case(&prop(P_DESC)) {
            // "d:" prefix: an empty description is still a non-empty value.
            p.desc = value.strip_prefix("d:").map(str::to_owned);
        }
    }
    p
}

/// Kaboome's own IDs: lowercase base32hex, like Google requires.
fn is_own_id(id: &str) -> bool {
    (5..=1024).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'v').contains(&b))
}

/// Graph ID → ID the engine may put into a UID (`[A-Za-z0-9-_.@]`), reversibly.
fn native_id(graph_id: &str) -> Option<String> {
    let mut out = String::with_capacity(graph_id.len() + 4);
    out.push_str(NATIVE_PREFIX);
    for c in graph_id.chars() {
        match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' => out.push(c),
            '=' => out.push('.'),
            '/' => out.push_str("@s"),
            '+' => out.push_str("@p"),
            _ => return None,
        }
    }
    (!graph_id.is_empty()).then_some(out)
}

fn graph_id(native: &str) -> Option<String> {
    let rest = native.strip_prefix(NATIVE_PREFIX)?;
    let mut out = String::with_capacity(rest.len());
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' => out.push(c),
            '.' => out.push('='),
            '@' => match chars.next()? {
                's' => out.push('/'),
                'p' => out.push('+'),
                _ => return None,
            },
            _ => return None,
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The listing window of a calendar at `now`.
fn window(cal: Cal, now: Timestamp) -> (Timestamp, Timestamp) {
    match cal {
        // Records are all-day events on 2000-01-01 (local), whatever the time zone.
        Cal::Data => ("1999-12-30T00:00:00Z".parse().expect("valid"), "2000-01-03T00:00:00Z".parse().expect("valid")),
        Cal::Primary(_) => {
            let day = now.as_second().div_euclid(86_400) * 86_400;
            let start = Timestamp::from_second(day).expect("within range") - SignedDuration::from_hours(24 * PAST_DAYS);
            (start, start + SignedDuration::from_hours(24 * (PAST_DAYS + FUTURE_DAYS)))
        }
    }
}

/// What `Page::next_sync_token` carries: the window start and the delta link.
#[derive(Debug, PartialEq, Eq)]
struct DeltaToken {
    start: i64,
    link: String,
}

impl DeltaToken {
    fn encode(&self) -> String {
        format!("ms1 {} {}", self.start, self.link)
    }

    fn parse(s: &str) -> Option<DeltaToken> {
        let mut it = s.splitn(3, ' ');
        if it.next()? != "ms1" {
            return None;
        }
        let start = it.next()?.parse().ok()?;
        let link = it.next()?;
        (link.starts_with(GRAPH_ORIGIN) && !link.contains(char::is_whitespace))
            .then(|| DeltaToken { start, link: link.to_owned() })
    }

    /// Whether the window has moved too far for this round to be continued.
    fn drifted(&self, current_start: Timestamp) -> bool {
        (current_start.as_second() - self.start).abs() > MAX_DRIFT_DAYS * 86_400
    }
}

/// The adapter's own bookkeeping, kept in `state_path`.
#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct State {
    /// Graph ID → Kaboome's own event behind it.
    #[serde(default)]
    own: BTreeMap<String, Own>,
    /// Graph IDs known to be native events (no property lookup needed), per calendar.
    #[serde(default)]
    native: BTreeMap<String, BTreeSet<String>>,
    /// Calendars listed in full since the property lookup was fixed. Before, own
    /// events could be taken for native ones; one full listing repairs that.
    #[serde(default)]
    relisted: BTreeSet<String>,
    /// Occurrence Graph ID → its series master, so a removed or cancelled series
    /// takes its occurrences along (Graph does not always report them one by one).
    #[serde(default)]
    series: BTreeMap<String, String>,
    /// Kaboome's entries in the data calendar that were there before and were missing in the
    /// last full listing, by Kaboome ID, with their `private` map. Kept until the sync goes on
    /// from that listing: if it broke off, the next one reports them again.
    #[serde(default)]
    gone: BTreeMap<String, BTreeMap<String, String>>,
}

/// Bumped when listings must be repeated once in full: `#series` came with
/// series occurrences filled in from their master (before, each occurrence came
/// in as an untitled busy event, and removed series left them behind).
fn relist_key(cal: Cal) -> String {
    format!("{}#series", cal_key(cal))
}

/// A series occurrence as Graph's delta sends it: only `id`, `start`, `end`,
/// `type` and `seriesMasterId`. The details are its master's.
fn is_occurrence(v: &Value) -> bool {
    v["type"].as_str() == Some("occurrence")
}

fn is_series_master(v: &Value) -> bool {
    v["type"].as_str() == Some("seriesMaster")
}

/// The occurrence with its master's details (title, place, status, attendees …)
/// and its own ID, times and etag.
fn fill_occurrence(occ: &Value, master: &Value) -> Value {
    let mut out = master.clone();
    if let (Some(o), Some(m)) = (out.as_object_mut(), occ.as_object()) {
        o.remove("recurrence");
        o.remove("@removed");
        for key in ["id", "start", "end", "type", "seriesMasterId", "@odata.etag", "originalStart"] {
            if let Some(v) = m.get(key) {
                o.insert(key.to_owned(), v.clone());
            }
        }
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct Own {
    cal: String,
    kbid: String,
    #[serde(default)]
    private: BTreeMap<String, String>,
}

fn cal_key(cal: Cal) -> &'static str {
    match cal {
        Cal::Data => "data",
        Cal::Primary(_) => "primary",
    }
}

impl State {
    fn graph_id_of(&self, cal: Cal, kbid: &str) -> Option<String> {
        self.own.iter().find(|(_, o)| o.cal == cal_key(cal) && o.kbid == kbid).map(|(g, _)| g.clone())
    }

    fn learn(&mut self, cal: Cal, gid: &str, props: &Props) {
        let natives = self.native.entry(cal_key(cal).to_owned()).or_default();
        match props.own() {
            Some(kbid) => {
                natives.remove(gid);
                let own = Own { cal: cal_key(cal).to_owned(), kbid: kbid.to_owned(), private: props.private.clone() };
                self.own.insert(gid.to_owned(), own);
            }
            // Kaboome's properties are never removed again: an own event that comes
            // without them (a lookup that came back short) stays own.
            None if self.own.get(gid).is_some_and(|o| o.cal == cal_key(cal)) => {}
            None => {
                natives.insert(gid.to_owned());
            }
        }
    }

    /// Notes what was `known` (by Graph ID) and is not in a full listing, which has the
    /// Kaboome IDs `listed`. `unread`: whether an entry is in it all the same.
    fn left_out(&mut self, known: BTreeMap<String, Own>, listed: &BTreeSet<String>, unread: impl Fn(&str) -> bool) {
        // Not one of them is left: rather something is wrong with the calendar or the answer
        // than that the user has deleted everything. These stay on this device.
        let plausible = known.values().any(|o| listed.contains(&o.kbid));
        for (gid, own) in known {
            if unread(&gid) {
                // Deleted while it was being listed: the next delta reports it, by this ID.
                self.own.entry(gid).or_insert(own);
            } else if plausible {
                self.gone.insert(own.kbid, own.private);
            }
        }
        self.gone.retain(|kbid, _| !listed.contains(kbid));
    }

    /// The noted deletions, without those that are `there` after all.
    fn tombstones(&mut self, there: &BTreeSet<String>) -> Vec<RemoteEvent> {
        self.gone.retain(|kbid, _| !there.contains(kbid));
        let gone = self.gone.iter().map(|(kbid, private)| {
            let ev = RemoteEvent::new(kbid.clone(), Timestamp::UNIX_EPOCH, Timestamp::UNIX_EPOCH);
            RemoteEvent { cancelled: true, etag: TOMBSTONE_ETAG.to_owned(), private: private.clone(), ..ev }
        });
        gone.collect()
    }

    fn forget(&mut self, cal: Cal, gid: &str) -> Option<Own> {
        if let Some(n) = self.native.get_mut(cal_key(cal)) {
            n.remove(gid);
        }
        self.own.remove(gid)
    }
}

/// Writes `bytes` readable only by the user (0600), atomically.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut f = opts.open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)
}

fn other(msg: impl Into<String>) -> ApiError {
    ApiError::Other(msg.into())
}

enum Method {
    Get,
    Post,
    Patch,
    Delete,
}

pub struct OutlookCalendar {
    agent: ureq::Agent,
    client: MsClient,
    account: Account,
    refresh_token: Zeroizing<String>,
    access: Option<AccessToken>,
    token_path: PathBuf,
    calendar: Option<String>,
    data_calendar: Option<String>,
    state_path: PathBuf,
    state: State,
    tz: TimeZone,
}

impl OutlookCalendar {
    /// `calendar`: `None` = the user's default calendar; `Some("")` = none chosen
    /// yet (then not connected); `Some(id)`. `data_calendar`: only for the private
    /// account. Rotated refresh tokens are written to `token_path`; the adapter's
    /// ID map lives in `state_path` (both 0600).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        client: MsClient,
        account: Account,
        refresh_token: Zeroizing<String>,
        token_path: PathBuf,
        calendar: Option<String>,
        data_calendar: Option<String>,
        state_path: PathBuf,
        tz: TimeZone,
    ) -> Self {
        // A lost or unreadable map is rebuilt from the next full listing.
        let state = std::fs::read(&state_path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        OutlookCalendar {
            agent: crate::http::agent(),
            client,
            account,
            refresh_token,
            access: None,
            token_path,
            calendar,
            data_calendar: data_calendar.filter(|d| !d.is_empty()),
            state_path,
            state,
            tz,
        }
    }

    /// The account's e-mail address (`mail`, else `userPrincipalName`).
    pub fn whoami(&mut self) -> Result<String, ApiError> {
        let v = self.call(Method::Get, &format!("{GRAPH}/me?$select=mail,userPrincipalName"), None, None)?;
        v["mail"]
            .as_str()
            .filter(|m| !m.is_empty())
            .or(v["userPrincipalName"].as_str())
            .map(str::to_owned)
            .ok_or_else(|| other("Microsoft Graph: /me without mail or userPrincipalName"))
    }

    /// Finds the data calendar (marked by an extended property) or creates it.
    pub fn ensure_data_calendar(&mut self) -> Result<String, ApiError> {
        for c in self.all_calendars()? {
            if props_of_calendar(&c) {
                let id = c["id"].as_str().unwrap_or_default().to_owned();
                self.data_calendar = Some(id.clone());
                return Ok(id);
            }
        }
        let mut created = Err(ApiError::Conflict);
        // A calendar the user named "Kaboome" already: 409, take another name.
        for name in ["Kaboome", "Kaboome data", "Kaboome data 2"] {
            let body = json!({
                "name": name,
                "singleValueExtendedProperties": [{ "id": prop(P_CALENDAR), "value": DATA_CALENDAR_MARKER }],
            });
            created = self.call(Method::Post, &format!("{GRAPH}/me/calendars"), None, Some(&body));
            if created != Err(ApiError::Conflict) {
                break;
            }
        }
        let id = created?["id"].as_str().ok_or_else(|| other(t!("google.calendarWithoutId")))?.to_owned();
        self.data_calendar = Some(id.clone());
        Ok(id)
    }

    fn all_calendars(&mut self) -> Result<Vec<Value>, ApiError> {
        let mut url = format!("{GRAPH}/me/calendars?$top=100&$expand={}", url_encode(&expand_props(&[P_CALENDAR])));
        let mut out = Vec::new();
        loop {
            let v = self.call(Method::Get, &url, None, None)?;
            out.extend(v["value"].as_array().into_iter().flatten().cloned());
            match v["@odata.nextLink"].as_str() {
                Some(next) => url = next.to_owned(),
                None => return Ok(out),
            }
        }
    }

    /// `/me/calendar` or `/me/calendars/{id}` of `cal`.
    fn cal_base(&self, cal: Cal) -> Result<String, ApiError> {
        let id = match cal {
            Cal::Primary(a) if a != self.account => {
                return Err(other(format!("Outlook adapter of {} asked for {}", self.account, a)));
            }
            Cal::Primary(_) => self.calendar.as_deref(),
            Cal::Data => Some(self.data_calendar.as_deref().ok_or_else(|| other("no Outlook data calendar"))?),
        };
        match id {
            None => Ok(format!("{GRAPH}/me/calendar")),
            Some("") => Err(other(format!("{}: no calendar chosen", self.account))),
            Some(id) => Ok(format!("{GRAPH}/me/calendars/{}", url_encode(id))),
        }
    }

    fn delta_url(&self, cal: Cal, (start, end): (Timestamp, Timestamp)) -> Result<String, ApiError> {
        let base = match (cal, &self.calendar) {
            (Cal::Primary(_), None) => format!("{GRAPH}/me/calendarView/delta"),
            _ => format!("{}/calendarView/delta", self.cal_base(cal)?),
        };
        Ok(format!(
            "{base}?startDateTime={}&endDateTime={}",
            url_encode(&start.to_string()),
            url_encode(&end.to_string())
        ))
    }

    fn event_url(gid: &str) -> String {
        format!("{GRAPH}/me/events/{}", url_encode(gid))
    }

    fn save_state(&self) -> Result<(), ApiError> {
        let bytes = serde_json::to_vec(&self.state).map_err(|e| other(e.to_string()))?;
        write_private(&self.state_path, &bytes).map_err(|e| other(format!("{}: {e}", self.state_path.display())))
    }

    fn token(&mut self) -> Result<String, ApiError> {
        if self.access.as_ref().is_none_or(|a| a.expires <= Instant::now()) {
            let (access, rotated) = msoauth::refresh(&self.agent, &self.client, &self.refresh_token).map_err(|e| {
                if e.is_expired() {
                    crate::oauth::note_expired(&self.token_path);
                }
                other(format!("{}: {e}", account_name(self.account)))
            })?;
            if let Some(new) = rotated {
                write_private(&self.token_path, new.as_bytes())
                    .map_err(|e| other(format!("{}: {e}", self.token_path.display())))?;
                self.refresh_token = new;
            }
            self.access = Some(access);
        }
        Ok(self.access.as_ref().expect("just set").token.to_string())
    }

    /// An access token for `/me/people` only (`PEOPLE_SCOPE`), apart from the
    /// calendar's, so a withdrawn optional consent never breaks the calendar.
    fn people_token(&mut self) -> Result<AccessToken, ApiError> {
        let (access, rotated) =
            msoauth::refresh_for(&self.agent, &self.client, &self.refresh_token, &[msoauth::PEOPLE_SCOPE])
                .map_err(|e| other(format!("{}: {e}", account_name(self.account))))?;
        if let Some(new) = rotated {
            write_private(&self.token_path, new.as_bytes())
                .map_err(|e| other(format!("{}: {e}", self.token_path.display())))?;
            self.refresh_token = new;
        }
        Ok(access)
    }

    /// One Graph call with retries for throttling and a token refresh on 401.
    fn call(
        &mut self,
        method: Method,
        url: &str,
        if_match: Option<&str>,
        body: Option<&Value>,
    ) -> Result<Value, ApiError> {
        if !url.starts_with(GRAPH_ORIGIN) {
            return Err(other("refusing to send the Microsoft token outside graph.microsoft.com"));
        }
        let mut delay = Duration::from_secs(1);
        let mut refreshed = false;
        for attempt in 0..6 {
            let token = Zeroizing::new(format!("Bearer {}", self.token()?));
            let result = match (&method, body) {
                (Method::Get, _) => with(self.agent.get(url), &token, if_match).call(),
                (Method::Delete, _) => with(self.agent.delete(url), &token, if_match).call(),
                (Method::Post, Some(b)) => with(self.agent.post(url), &token, if_match).send_json(b),
                (Method::Patch, Some(b)) => with(self.agent.patch(url), &token, if_match).send_json(b),
                (Method::Post | Method::Patch, None) => unreachable!("POST/PATCH always has a body"),
            };
            let mut resp = result.map_err(|e| other(t!("google.network", error = e)))?;
            let status = resp.status().as_u16();
            let retry_after = resp
                .headers()
                .get("retry-after")
                .and_then(|h| h.to_str().ok())
                .and_then(|s| s.trim().parse::<u64>().ok());
            let text = crate::http::read_body(&mut resp).map_err(|e| other(t!("google.network", error = e)))?;
            let json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            let code = json["error"]["code"].as_str().unwrap_or_default().to_owned();
            match classify(status, &code) {
                Outcome::Ok => return Ok(json),
                Outcome::Unauthorized if !refreshed => {
                    refreshed = true;
                    self.access = None;
                }
                Outcome::Throttled if attempt < 5 => {
                    std::thread::sleep(retry_after.map_or(delay, |s| Duration::from_secs(s.clamp(1, 120))));
                    delay *= 2;
                }
                Outcome::Err(e) => return Err(e),
                Outcome::Unauthorized | Outcome::Throttled | Outcome::Other => {
                    let msg = json["error"]["message"].as_str().map_or_else(|| t!("google.noMessage"), str::to_owned);
                    let msg = format!("Microsoft Graph {status} {code}: {msg}");
                    return Err(if status == 403 { ApiError::Refused(msg) } else { other(msg) });
                }
            }
        }
        Err(other("Microsoft Graph keeps answering with errors, try again later"))
    }

    // ---- Mapping ----

    fn to_json(&self, ev: &RemoteEvent, own: bool, insert: bool) -> Value {
        let mut v = json!({
            "subject": ev.summary,
            "body": { "contentType": "text", "content": ev.description },
            "location": { "displayName": ev.location },
            "start": self.when(ev.start, ev.all_day),
            "end": self.when(ev.end, ev.all_day),
            "isAllDay": ev.all_day,
            "showAs": if ev.busy { "busy" } else { "free" },
        });
        if own {
            let private = serde_json::to_string(&ev.private).expect("Strings");
            v["singleValueExtendedProperties"] = json!([
                { "id": prop(P_KBID), "value": ev.id },
                { "id": prop(P_PRIVATE), "value": private },
                // Verbatim: Exchange may reformat bodies, sealed records must survive.
                { "id": prop(P_DESC), "value": format!("d:{}", ev.description) },
            ]);
        }
        if ev.invite {
            // Graph sends the invitations (and later updates) itself.
            let guests: Vec<Value> = ev
                .attendees
                .iter()
                .map(|a| {
                    json!({
                        "emailAddress": { "address": a.address.trim_start_matches("mailto:"), "name": a.name },
                        "type": if a.optional { "optional" } else { "required" },
                    })
                })
                .collect();
            v["attendees"] = json!(guests);
            if insert {
                v["isReminderOn"] = json!(false);
                v["sensitivity"] = json!("private");
                v["responseRequested"] = json!(true);
                v["allowNewTimeProposals"] = json!(false);
            }
        } else if insert {
            // Only Kaboome's own events are ever inserted: no reminder, nothing for others to see,
            // no attendees (so no invitations).
            v["isReminderOn"] = json!(false);
            v["sensitivity"] = json!("private");
            v["responseRequested"] = json!(false);
        }
        v
    }

    fn when(&self, t: Timestamp, all_day: bool) -> Value {
        // Graph: all-day events start and end at midnight; the date is floating.
        let dt = if all_day {
            format!("{}T00:00:00", t.to_zoned_datetime(self.tz.clone()).date())
        } else {
            t.strftime("%Y-%m-%dT%H:%M:%S").to_string()
        };
        json!({ "dateTime": dt, "timeZone": "UTC" })
    }

    fn parse_when(&self, v: &Value, all_day: bool) -> Option<Timestamp> {
        let dt: DateTime = v["dateTime"].as_str()?.parse().ok()?;
        if all_day {
            return Some(dt.date().to_zoned_datetime(self.tz.clone()).ok()?.timestamp());
        }
        let tz = match v["timeZone"].as_str().unwrap_or("UTC") {
            "UTC" | "" => TimeZone::UTC,
            // Only if the Prefer header was ignored; Windows zone names fall back to UTC.
            name => TimeZone::get(name).unwrap_or(TimeZone::UTC),
        };
        Some(dt.to_zoned_datetime(tz).ok()?.timestamp())
    }

    /// The busy times in an answer to `getSchedule`: also tentative and away, as for the user.
    fn busy_of(&self, v: &Value) -> Vec<(Timestamp, Timestamp)> {
        v["value"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|s| s["scheduleItems"].as_array().into_iter().flatten())
            .filter(|i| matches!(i["status"].as_str(), Some("busy" | "tentative" | "oof")))
            .filter_map(|i| Some((self.parse_when(&i["start"], false)?, self.parse_when(&i["end"], false)?)))
            .collect()
    }

    fn parse_event(&self, v: &Value, props: &Props) -> Result<RemoteEvent, ApiError> {
        let gid = v["id"].as_str().ok_or_else(|| other(t!("google.eventWithoutId")))?;
        let own = props.own();
        let id = match own {
            Some(k) => k.to_owned(),
            None => native_id(gid).ok_or_else(|| other("Microsoft Graph: unexpected event ID format"))?,
        };
        let all_day = v["isAllDay"].as_bool().unwrap_or(false);
        let start = self.parse_when(&v["start"], all_day).unwrap_or(Timestamp::UNIX_EPOCH);
        let end = self.parse_when(&v["end"], all_day).unwrap_or(start);
        let mut ev = RemoteEvent::new(id, start, end);
        let s = |x: &Value| x.as_str().unwrap_or_default().to_owned();
        ev.etag = v["@odata.etag"].as_str().or(v["changeKey"].as_str()).unwrap_or_default().to_owned();
        ev.cancelled = v["isCancelled"].as_bool().unwrap_or(false);
        ev.summary = s(&v["subject"]);
        ev.description = props.desc.clone().unwrap_or_else(|| s(&v["body"]["content"]));
        ev.location = s(&v["location"]["displayName"]);
        ev.all_day = all_day;
        ev.busy = v["showAs"].as_str() != Some("free");
        ev.organizer =
            v["organizer"]["emailAddress"]["address"].as_str().filter(|a| !a.is_empty()).map(|a| format!("mailto:{a}"));
        ev.attendees = v["attendees"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                let email = a["emailAddress"]["address"].as_str().filter(|e| !e.is_empty())?;
                Some(Attendee {
                    address: format!("mailto:{email}"),
                    name: s(&a["emailAddress"]["name"]),
                    status: match a["status"]["response"].as_str() {
                        Some("accepted" | "organizer") => "ACCEPTED",
                        Some("declined") => "DECLINED",
                        Some("tentativelyAccepted") => "TENTATIVE",
                        Some("none" | "notResponded") => "NEEDS-ACTION",
                        _ => "",
                    }
                    .to_owned(),
                    resource: a["type"].as_str() == Some("resource"),
                    optional: a["type"].as_str() == Some("optional"),
                    tag: String::new(),
                })
            })
            .collect();
        let online = &v["onlineMeeting"];
        ev.dial_in.id = online["conferenceId"].as_str().map(str::to_owned);
        ev.dial_in.phones = online["tollNumber"].as_str().into_iter()
            .chain(online["tollFreeNumbers"].as_array().into_iter().flatten().filter_map(Value::as_str))
            .map(str::to_owned).collect();
        ev.ical_uid = v["iCalUId"].as_str().map(str::to_owned);
        ev.conference = v["onlineMeeting"]["joinUrl"]
            .as_str()
            .or(v["onlineMeetingUrl"].as_str())
            .filter(|u| !u.is_empty())
            .map(str::to_owned);
        ev.link = v["webLink"].as_str().map(str::to_owned);
        ev.organizer_self = v["isOrganizer"].as_bool().unwrap_or(true);
        ev.editable = ev.organizer_self;
        ev.declined = !ev.organizer_self && v["responseStatus"]["response"].as_str() == Some("declined");
        ev.accepted = !ev.organizer_self && v["responseStatus"]["response"].as_str() == Some("accepted");
        if own.is_some() {
            ev.private.clone_from(&props.private);
        }
        ev.updated = v["lastModifiedDateTime"].as_str().and_then(|u| u.parse().ok()).unwrap_or(Timestamp::UNIX_EPOCH);
        Ok(ev)
    }

    fn tombstone(&self, cal: Cal, id: &str) -> RemoteEvent {
        let mut ev = RemoteEvent::new(id.to_owned(), Timestamp::UNIX_EPOCH, Timestamp::UNIX_EPOCH);
        ev.cancelled = true;
        ev.etag = TOMBSTONE_ETAG.to_owned();
        if let Some(gid) = self.state.graph_id_of(cal, id) {
            ev.private = self.state.own[&gid].private.clone();
        }
        ev
    }

    // ---- Delta ----

    /// Graph IDs of changed events whose extended properties must be fetched.
    fn needs_props(&self, cal: Cal, items: &[Value], incremental: bool) -> Vec<String> {
        let natives = self.state.native.get(cal_key(cal));
        items
            .iter()
            .filter(|v| v.get("@removed").is_none() && !is_occurrence(v) && !is_series_master(v))
            .filter_map(|v| v["id"].as_str())
            .filter(|gid| !incremental || !natives.is_some_and(|n| n.contains(*gid)))
            .map(str::to_owned)
            .collect()
    }

    fn fetch_props(
        &mut self,
        cal: Cal,
        gids: &[String],
        win: (Timestamp, Timestamp),
    ) -> Result<BTreeMap<String, Props>, ApiError> {
        let mut out = BTreeMap::new();
        if gids.len() > SINGLE_LOOKUPS {
            let wanted: BTreeSet<&str> = gids.iter().map(String::as_str).collect();
            let mut url = props_listing_url(&self.cal_base(cal)?, win);
            loop {
                let v = self.call(Method::Get, &url, None, None)?;
                for item in v["value"].as_array().into_iter().flatten() {
                    if let Some(gid) = item["id"].as_str().filter(|g| wanted.contains(g)) {
                        out.insert(gid.to_owned(), props_of(item));
                    }
                }
                match v["@odata.nextLink"].as_str() {
                    Some(next) => url = next.to_owned(),
                    None => break,
                }
            }
        }
        let missing: Vec<&String> = gids.iter().filter(|g| !out.contains_key(*g)).collect();
        for gid in missing {
            let url = format!("{}?$select=id&$expand={}", Self::event_url(gid), url_encode(&expand_event_props()));
            match self.call(Method::Get, &url, None, None) {
                Ok(v) => {
                    out.insert(gid.clone(), props_of(&v));
                }
                // Deleted meanwhile: the next delta reports it.
                Err(ApiError::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    }

    /// Fills series occurrences from their masters (fetching masters this round
    /// did not bring). An occurrence whose master is gone becomes a removal.
    fn resolve_series(&mut self, items: Vec<Value>) -> Result<Vec<Value>, ApiError> {
        let mut masters: BTreeMap<String, Option<Value>> = items
            .iter()
            .filter(|v| is_series_master(v) && v.get("@removed").is_none())
            .filter_map(|v| Some((v["id"].as_str()?.to_owned(), Some(v.clone()))))
            .collect();
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            if !is_occurrence(&item) || item.get("@removed").is_some() {
                out.push(item);
                continue;
            }
            let Some(mid) = item["seriesMasterId"].as_str().map(str::to_owned) else {
                out.push(item);
                continue;
            };
            if !masters.contains_key(&mid) {
                let master = match self.call(Method::Get, &Self::event_url(&mid), None, None) {
                    Ok(v) => Some(v),
                    Err(ApiError::NotFound) => None,
                    Err(e) => return Err(e),
                };
                masters.insert(mid.clone(), master);
            }
            match &masters[&mid] {
                Some(m) => out.push(fill_occurrence(&item, m)),
                None => out.push(json!({ "id": item["id"], "@removed": { "reason": "deleted" } })),
            }
        }
        Ok(out)
    }

    /// Turns a delta round into events for the engine and updates the ID map.
    fn absorb(
        &mut self,
        cal: Cal,
        items: Vec<Value>,
        props: &BTreeMap<String, Props>,
        incremental: bool,
    ) -> Result<Vec<RemoteEvent>, ApiError> {
        // An event may come several times in one round: the last one counts.
        let mut latest: BTreeMap<String, Value> = BTreeMap::new();
        let mut order = Vec::new();
        for item in items {
            let Some(gid) = item["id"].as_str().map(str::to_owned) else { continue };
            if latest.insert(gid.clone(), item).is_none() {
                order.push(gid);
            }
        }
        let was_native = self.state.native.get(cal_key(cal)).cloned().unwrap_or_default();
        let mut known = BTreeMap::new();
        if !incremental {
            if cal == Cal::Data {
                known.clone_from(&self.state.own);
                known.retain(|_, o| o.cal == cal_key(cal));
            }
            // A full listing replaces what was known about this calendar.
            self.state.own.retain(|_, o| o.cal != cal_key(cal));
            self.state.native.remove(cal_key(cal));
            if matches!(cal, Cal::Primary(_)) {
                self.state.series.clear();
            }
        }
        let mut seen_kbids = BTreeSet::new();
        let mut events = Vec::new();
        for gid in order {
            let item = &latest[&gid];
            // A removed series takes its known occurrences along.
            if item.get("@removed").is_some() || (is_series_master(item) && item["isCancelled"].as_bool() == Some(true))
            {
                let occurrences: Vec<String> =
                    self.state.series.iter().filter(|(_, m)| **m == gid).map(|(o, _)| o.clone()).collect();
                for occ in occurrences {
                    self.state.series.remove(&occ);
                    self.state.forget(cal, &occ);
                    if incremental && let Some(id) = native_id(&occ) {
                        let gone = RemoteEvent::new(id, Timestamp::UNIX_EPOCH, Timestamp::UNIX_EPOCH);
                        events.push(RemoteEvent { cancelled: true, etag: TOMBSTONE_ETAG.to_owned(), ..gone });
                    }
                }
            }
            if is_series_master(item) && item.get("@removed").is_none() {
                // Only its occurrences are events. Older versions passed the master on
                // as an event of its own: withdraw that.
                self.state.forget(cal, &gid);
                if incremental && let Some(id) = native_id(&gid) {
                    let gone = RemoteEvent::new(id, Timestamp::UNIX_EPOCH, Timestamp::UNIX_EPOCH);
                    events.push(RemoteEvent { cancelled: true, etag: TOMBSTONE_ETAG.to_owned(), ..gone });
                }
                continue;
            }
            if item.get("@removed").is_some() {
                self.state.series.remove(&gid);
                let forgotten = self.state.forget(cal, &gid);
                if !incremental {
                    continue;
                }
                let ev = match forgotten {
                    Some(own) if own.cal == cal_key(cal) => {
                        let mut ev = RemoteEvent::new(own.kbid, Timestamp::UNIX_EPOCH, Timestamp::UNIX_EPOCH);
                        ev.private = own.private;
                        ev
                    }
                    _ => match native_id(&gid) {
                        Some(id) => RemoteEvent::new(id, Timestamp::UNIX_EPOCH, Timestamp::UNIX_EPOCH),
                        None => continue,
                    },
                };
                events.push(RemoteEvent { cancelled: true, etag: TOMBSTONE_ETAG.to_owned(), ..ev });
                continue;
            }
            if let Some(mid) = item["seriesMasterId"].as_str() {
                self.state.series.insert(gid.clone(), mid.to_owned());
            }
            let p = match props.get(&gid) {
                Some(p) => p.clone(),
                // Series occurrences are never Kaboome's own events.
                None if is_occurrence(item) => Props::default(),
                None if self.state.native.get(cal_key(cal)).is_some_and(|n| n.contains(&gid)) => Props::default(),
                // Neither fetched nor known (deleted meanwhile): wait for the next round.
                None => continue,
            };
            self.state.learn(cal, &gid, &p);
            let ev = self.parse_event(item, &p)?;
            // Two Graph events with one Kaboome ID (two devices inserted at once): expose one.
            if p.own().is_some() && !seen_kbids.insert(ev.id.clone()) {
                continue;
            }

            if !incremental && ev.cancelled {
                continue;
            }
            let own = p.own().is_some();
            events.push(ev);
            // An own event may have been passed on as a native one before (see
            // `props_listing_url`): a full listing withdraws that copy again.
            if own
                && !incremental
                && matches!(cal, Cal::Primary(_))
                && (was_native.contains(&gid) || !self.state.relisted.contains(&relist_key(cal)))
                && let Some(nid) = native_id(&gid)
            {
                let gone = RemoteEvent::new(nid, Timestamp::UNIX_EPOCH, Timestamp::UNIX_EPOCH);
                events.push(RemoteEvent { cancelled: true, etag: TOMBSTONE_ETAG.to_owned(), ..gone });
            }
        }
        if !incremental && cal == Cal::Data {
            self.state.left_out(known, &seen_kbids, |gid| latest.get(gid).is_some_and(|v| v.get("@removed").is_none()));
        }
        Ok(events)
    }

    /// What was missing in a full listing (`State::gone`) and a second question does not find
    /// either, as tombstones.
    fn deletions(&mut self, cal: Cal, win: (Timestamp, Timestamp)) -> Result<Vec<RemoteEvent>, ApiError> {
        let ids: Vec<String> = self.state.gone.keys().cloned().collect();
        let mut there = BTreeSet::new();
        if ids.len() > SINGLE_LOOKUPS {
            let mut next = Some(props_listing_url(&self.cal_base(cal)?, win));
            while let Some(url) = next {
                let v = self.call(Method::Get, &url, None, None)?;
                there.extend(v["value"].as_array().into_iter().flatten().filter_map(|i| props_of(i).kbid));
                next = v["@odata.nextLink"].as_str().map(str::to_owned);
            }
        } else {
            for id in ids {
                if self.search_own(cal, &id)?.is_some() {
                    there.insert(id);
                }
            }
        }
        Ok(self.state.tombstones(&there))
    }

    // ---- Own events ----

    /// The Graph event holding Kaboome's `kbid`, if any.
    fn find_own(&mut self, cal: Cal, kbid: &str) -> Result<Option<(String, Value)>, ApiError> {
        let expand = url_encode(&expand_event_props());
        if let Some(gid) = self.state.graph_id_of(cal, kbid) {
            match self.call(Method::Get, &format!("{}?$expand={expand}", Self::event_url(&gid)), None, None) {
                Ok(v) if props_of(&v).own() == Some(kbid) => return Ok(Some((gid, v))),
                Ok(_) | Err(ApiError::NotFound) => {
                    self.state.forget(cal, &gid);
                }
                Err(e) => return Err(e),
            }
        }
        let result = self.search_own(cal, kbid)?;
        self.save_state()?;
        Ok(result)
    }

    /// Asks the calendar `cal` itself for `kbid`, whatever this device knows of it.
    fn search_own(&mut self, cal: Cal, kbid: &str) -> Result<Option<(String, Value)>, ApiError> {
        let expand = url_encode(&expand_event_props());
        let filter =
            format!("singleValueExtendedProperties/Any(ep: ep/id eq '{}' and ep/value eq '{kbid}')", prop(P_KBID));
        let url = format!("{}/events?$filter={}&$expand={expand}&$top=5", self.cal_base(cal)?, url_encode(&filter));
        let v = self.call(Method::Get, &url, None, None)?;
        let found = v["value"].as_array().and_then(|a| a.first()).cloned();
        Ok(match found {
            Some(item) => {
                let gid = item["id"].as_str().ok_or_else(|| other(t!("google.eventWithoutId")))?.to_owned();
                self.state.learn(cal, &gid, &props_of(&item));
                Some((gid, item))
            }
            None => None,
        })
    }

    fn create(&mut self, cal: Cal, ev: &RemoteEvent) -> Result<RemoteEvent, ApiError> {
        let body = self.to_json(ev, true, true);
        let v = self.call(Method::Post, &format!("{}/events", self.cal_base(cal)?), None, Some(&body))?;
        self.saved_own(cal, &v, ev)
    }

    /// After POST/PATCH: Graph does not echo extended properties, Kaboome knows them.
    fn saved_own(&mut self, cal: Cal, v: &Value, ev: &RemoteEvent) -> Result<RemoteEvent, ApiError> {
        let gid = v["id"].as_str().ok_or_else(|| other(t!("google.eventWithoutId")))?.to_owned();
        let p = Props { kbid: Some(ev.id.clone()), private: ev.private.clone(), desc: Some(ev.description.clone()) };
        self.state.learn(cal, &gid, &p);
        self.save_state()?;
        self.parse_event(v, &p)
    }

    /// Fields of `ev` that differ from `cur` (so untouched HTML bodies etc. stay).
    fn native_patch(&self, ev: &RemoteEvent, cur: &RemoteEvent) -> Value {
        let full = self.to_json(ev, false, false);
        let mut patch = serde_json::Map::new();
        if ev.summary != cur.summary {
            patch.insert("subject".into(), full["subject"].clone());
        }
        if ev.description != cur.description {
            patch.insert("body".into(), full["body"].clone());
        }
        if ev.location != cur.location {
            patch.insert("location".into(), full["location"].clone());
        }
        if (ev.start, ev.end, ev.all_day) != (cur.start, cur.end, cur.all_day) {
            for k in ["start", "end", "isAllDay"] {
                patch.insert(k.into(), full[k].clone());
            }
        }
        if ev.busy != cur.busy {
            patch.insert("showAs".into(), full["showAs"].clone());
        }
        Value::Object(patch)
    }
}

fn props_of_calendar(c: &Value) -> bool {
    c["singleValueExtendedProperties"].as_array().into_iter().flatten().any(|ep| {
        ep["id"].as_str().is_some_and(|id| id.eq_ignore_ascii_case(&prop(P_CALENDAR)))
            && ep["value"].as_str() == Some(DATA_CALENDAR_MARKER)
    })
}

enum Outcome {
    Ok,
    Unauthorized,
    Throttled,
    Err(ApiError),
    Other,
}

fn classify(status: u16, code: &str) -> Outcome {
    let lc = code.to_ascii_lowercase();
    match status {
        200..=299 => Outcome::Ok,
        401 => Outcome::Unauthorized,
        429 | 503 | 504 => Outcome::Throttled,
        410 => Outcome::Err(ApiError::Gone),
        _ if lc.contains("syncstate") || lc.contains("resyncrequired") || lc.contains("deltatoken") => {
            Outcome::Err(ApiError::Gone)
        }
        404 => Outcome::Err(ApiError::NotFound),
        400 if lc == "errorinvalididmalformed" => Outcome::Err(ApiError::NotFound),
        412 => Outcome::Err(ApiError::PreconditionFailed),
        // Exchange's change-key mismatch.
        409 if lc == "errorirresolvableconflict" => Outcome::Err(ApiError::PreconditionFailed),
        409 => Outcome::Err(ApiError::Conflict),
        _ => Outcome::Other,
    }
}

fn with<B>(req: ureq::RequestBuilder<B>, token: &str, if_match: Option<&str>) -> ureq::RequestBuilder<B> {
    let req = req.header("Authorization", token).header("Prefer", PREFER);
    match if_match {
        Some(etag) => req.header("If-Match", etag),
        None => req,
    }
}

/// Entries of Graph's `/me/people`: one contact per address, with the display name.
fn people_of(list: &Value) -> Vec<kaboome_core::people::Contact> {
    let mut out = Vec::new();
    for p in list.as_array().into_iter().flatten() {
        let name = p["displayName"].as_str().unwrap_or_default().to_owned();
        for e in p["scoredEmailAddresses"].as_array().into_iter().flatten() {
            if let Some(email) = e["address"].as_str().and_then(kaboome_core::people::normalize_email) {
                out.push(kaboome_core::people::Contact { email, name: name.clone() });
            }
        }
    }
    out
}

impl CalendarApi for OutlookCalendar {
    /// The ID is a property Kaboome looks for before it writes, not a key of Graph's.
    fn unique_ids(&self, _cal: Cal) -> bool {
        false
    }
    /// `get` answers with a made-up tombstone for whatever is not there.
    fn remembers_deletions(&self, _cal: Cal) -> bool {
        false
    }

    fn connected(&self, account: Account) -> bool {
        account == self.account && self.calendar.as_deref() != Some("")
    }

    /// Calendars the user may write to, without Kaboome's data calendar.
    fn calendars(&mut self, account: Account) -> Result<Vec<CalendarChoice>, ApiError> {
        if account != self.account {
            return Ok(Vec::new());
        }
        let data = self.data_calendar.clone();
        let mut out: Vec<CalendarChoice> = self
            .all_calendars()?
            .iter()
            .filter(|c| c["canEdit"].as_bool().unwrap_or(false) && !props_of_calendar(c))
            .filter(|c| c["id"].as_str() != data.as_deref())
            .map(|c| CalendarChoice {
                id: c["id"].as_str().unwrap_or_default().to_owned(),
                name: c["name"].as_str().unwrap_or_default().to_owned(),
                primary: c["isDefaultCalendar"].as_bool().unwrap_or(false),
            })
            .collect();
        out.sort_by_key(|c| (!c.primary, c.name.to_lowercase()));
        Ok(out)
    }

    /// All calendars of the account, also those shared with the user, without
    /// Kaboome's own.
    fn readable_calendars(&mut self, account: Account) -> Result<Vec<CalendarChoice>, ApiError> {
        if account != self.account {
            return Ok(Vec::new());
        }
        let data = self.data_calendar.clone();
        let mut out: Vec<CalendarChoice> = self
            .all_calendars()?
            .iter()
            .filter(|c| !props_of_calendar(c) && c["id"].as_str() != data.as_deref())
            .map(|c| CalendarChoice {
                id: c["id"].as_str().unwrap_or_default().to_owned(),
                name: c["name"].as_str().unwrap_or_default().to_owned(),
                primary: c["isDefaultCalendar"].as_bool().unwrap_or(false),
            })
            .collect();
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
        let base = format!("{GRAPH}/me/calendars/{}", url_encode(calendar));
        let mut url = props_listing_url(&base, (from, to));
        let mut events = Vec::new();
        loop {
            let v = self.call(Method::Get, &url, None, None)?;
            for item in v["value"].as_array().into_iter().flatten() {
                if let Ok(e) = self.parse_event(item, &Props::default()) {
                    events.push(e);
                }
            }
            match v["@odata.nextLink"].as_str() {
                Some(next) => url = next.to_owned(),
                None => return Ok(events),
            }
        }
    }

    fn list(&mut self, cal: Cal, sync_token: Option<&str>) -> Result<Page, ApiError> {
        let win = window(cal, Timestamp::now());
        let (mut url, start, incremental) = match sync_token {
            Some(t) => {
                let tok = DeltaToken::parse(t).ok_or(ApiError::Gone)?;
                if tok.drifted(win.0) || !self.state.relisted.contains(&relist_key(cal)) {
                    return Err(ApiError::Gone);
                }
                (tok.link, tok.start, true)
            }
            None => (self.delta_url(cal, win)?, win.0.as_second(), false),
        };
        let mut items = Vec::new();
        let link = loop {
            let v = match self.call(Method::Get, &url, None, None) {
                // A delta link Graph no longer knows.
                Err(ApiError::NotFound) if incremental => return Err(ApiError::Gone),
                other => other?,
            };
            items.extend(v["value"].as_array().into_iter().flatten().cloned());
            if let Some(next) = v["@odata.nextLink"].as_str() {
                url = next.to_owned();
                continue;
            }
            break v["@odata.deltaLink"].as_str().ok_or_else(|| other("Microsoft Graph: no deltaLink"))?.to_owned();
        };
        let items = self.resolve_series(items)?;
        let wanted = self.needs_props(cal, &items, incremental);
        let props = self.fetch_props(cal, &wanted, win)?;
        let mut events = self.absorb(cal, items, &props, incremental)?;
        if !incremental {
            self.state.relisted.insert(relist_key(cal));
        }
        if cal == Cal::Data {
            if incremental {
                // The sync went on from the full listing, so it has taken these in.
                self.state.gone.clear();
            } else {
                events.extend(self.deletions(cal, win)?);
            }
        }
        self.save_state()?;
        let token = DeltaToken { start, link };
        if DeltaToken::parse(&token.encode()).is_none() {
            return Err(other("Microsoft Graph: unexpected deltaLink"));
        }
        Ok(Page { events, next_sync_token: token.encode() })
    }

    fn get(&mut self, cal: Cal, id: &str) -> Result<RemoteEvent, ApiError> {
        if is_own_id(id) {
            return match self.find_own(cal, id)? {
                Some((_, v)) => self.parse_event(&v, &props_of(&v)),
                None => Ok(self.tombstone(cal, id)),
            };
        }
        let gid = graph_id(id).ok_or(ApiError::NotFound)?;
        let url = format!("{}?$expand={}", Self::event_url(&gid), url_encode(&expand_event_props()));
        let v = self.call(Method::Get, &url, None, None)?;
        self.parse_event(&v, &props_of(&v))
    }

    fn insert(&mut self, cal: Cal, ev: &RemoteEvent) -> Result<RemoteEvent, ApiError> {
        if !is_own_id(&ev.id) {
            return Err(ApiError::Other(t!("api.badEventId", id = format!("{:?}", ev.id))));
        }
        if self.find_own(cal, &ev.id)?.is_some() {
            return Err(ApiError::Conflict);
        }
        self.create(cal, ev)
    }

    fn update(&mut self, cal: Cal, ev: &RemoteEvent, if_match: &str) -> Result<RemoteEvent, ApiError> {
        if is_own_id(&ev.id) {
            return match self.find_own(cal, &ev.id)? {
                None if if_match == TOMBSTONE_ETAG => self.create(cal, ev),
                None => Err(ApiError::PreconditionFailed),
                Some((_, cur)) if cur["@odata.etag"].as_str() != Some(if_match) => Err(ApiError::PreconditionFailed),
                Some((gid, _)) => {
                    let body = self.to_json(ev, true, false);
                    let v = self.call(Method::Patch, &Self::event_url(&gid), Some(if_match), Some(&body))?;
                    self.saved_own(cal, &v, ev)
                }
            };
        }
        let gid = graph_id(&ev.id).ok_or(ApiError::NotFound)?;
        let cur_json = self.call(Method::Get, &Self::event_url(&gid), None, None)?;
        let cur = self.parse_event(&cur_json, &Props::default())?;
        if cur.etag != if_match {
            return Err(ApiError::PreconditionFailed);
        }
        let patch = self.native_patch(ev, &cur);
        if patch.as_object().is_some_and(serde_json::Map::is_empty) {
            return Ok(cur);
        }
        let v = self.call(Method::Patch, &Self::event_url(&gid), Some(if_match), Some(&patch))?;
        self.parse_event(&v, &Props::default())
    }

    /// Graph cannot suppress notifications: deleting a meeting one organizes
    /// cancels it for the attendees (Kaboome's own events have none).
    fn delete(&mut self, cal: Cal, id: &str, if_match: &str) -> Result<(), ApiError> {
        let gid = if is_own_id(id) {
            match self.find_own(cal, id)? {
                None => return Ok(()),
                Some((_, cur)) if cur["@odata.etag"].as_str() != Some(if_match) => {
                    return Err(ApiError::PreconditionFailed);
                }
                Some((gid, _)) => gid,
            }
        } else {
            graph_id(id).ok_or(ApiError::NotFound)?
        };
        match self.call(Method::Delete, &Self::event_url(&gid), Some(if_match), None) {
            Ok(_) | Err(ApiError::NotFound) => {
                self.state.forget(cal, &gid);
                self.save_state()
            }
            Err(e) => Err(e),
        }
    }

    /// The people the user works with (`/me/people`). Needs `PEOPLE_SCOPE`.
    fn contacts(&mut self, _account: Account) -> Result<Vec<kaboome_core::people::Contact>, ApiError> {
        let people = self.people_token()?;
        let calendar = self.access.replace(people);
        let res = self.call(
            Method::Get,
            &format!("{GRAPH}/me/people?$top=500&$select=displayName,scoredEmailAddresses"),
            None,
            None,
        );
        self.access = calendar;
        Ok(people_of(&res?["value"]))
    }

    /// `getSchedule`, for work and school accounts only. Needs no further permission. The
    /// answer can hold subject and place, if a guest shares them: only the times are read.
    fn guests_busy(
        &mut self,
        _account: Account,
        who: &[String],
        from: Timestamp,
        to: Timestamp,
    ) -> Result<Vec<(Timestamp, Timestamp)>, ApiError> {
        let time = |t: Timestamp| json!({ "dateTime": t.strftime("%Y-%m-%dT%H:%M:%S").to_string(), "timeZone": "UTC" });
        let mut out = Vec::new();
        for who in who.chunks(SCHEDULES_AT_ONCE) {
            let body = json!({ "schedules": who, "startTime": time(from), "endTime": time(to) });
            let v = self.call(Method::Post, &format!("{GRAPH}/me/calendar/getSchedule"), None, Some(&body))?;
            out.extend(self.busy_of(&v));
        }
        Ok(out)
    }

    /// `POST /me/events/{id}/decline`. The organizer gets the answer (Graph has
    /// no other way to let them know); Outlook then removes the event from the
    /// calendar, so the next delta reports it as deleted.
    ///
    /// Some invitations ask for no answer (webinars, large mailings): Graph then
    /// refuses to decline ("the meeting organizer hasn't requested a response").
    /// There is nobody to tell, so the event is just removed from the calendar.
    fn decline(&mut self, cal: Cal, id: &str, _if_match: &str) -> Result<(), ApiError> {
        if is_own_id(id) {
            return Err(ApiError::Other(t!("api.notInvited")));
        }
        let gid = graph_id(id).ok_or(ApiError::NotFound)?;
        let url = format!("{}/decline", Self::event_url(&gid));
        let declined = match self.call(Method::Post, &url, None, Some(&json!({ "sendResponse": true }))) {
            Err(ApiError::Other(m)) if no_response_requested(&m) => {
                self.call(Method::Delete, &Self::event_url(&gid), None, None).map(drop)
            }
            other => other.map(drop),
        };
        match declined {
            Ok(()) | Err(ApiError::NotFound) => {
                self.state.forget(cal, &gid);
                self.save_state()
            }
            Err(e) => Err(e),
        }
    }
}

/// Graph's answer when an invitation asks for no response and cannot be declined.
fn no_response_requested(message: &str) -> bool {
    message.to_ascii_lowercase().contains("requested a response")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_are_read_one_per_address() {
        let v = json!([
            { "displayName": "Kim Lee", "scoredEmailAddresses": [{ "address": "Kim@X.de" }] },
            { "displayName": "Room", "scoredEmailAddresses": [] }
        ]);
        let got: Vec<(String, String)> = people_of(&v).into_iter().map(|c| (c.email, c.name)).collect();
        assert_eq!(got, vec![("kim@x.de".into(), "Kim Lee".into())]);
    }

    #[test]
    fn only_the_times_of_a_schedule_are_read() {
        let at = |t: &str| json!({ "dateTime": format!("2026-11-17T{t}:00.0000000"), "timeZone": "UTC" });
        let item = |status: &str, from: &str, to: &str| json!({ "status": status, "subject": "Secret", "start": at(from), "end": at(to) });
        let v = json!({ "value": [
            { "scheduleId": "kim@x.de", "scheduleItems": [item("busy", "13:00", "14:00"), item("free", "15:00", "16:00")] },
            { "scheduleId": "lou@y.de", "error": { "message": "not found" } }
        ] });
        let t = |s: &str| s.parse::<Timestamp>().unwrap();
        assert_eq!(api("sched").busy_of(&v), vec![(t("2026-11-17T13:00:00Z"), t("2026-11-17T14:00:00Z"))]);
    }

    #[test]
    fn invitations_without_requested_response_are_recognised() {
        assert!(no_response_requested(
            "Microsoft Graph 400: ErrorInvalidRequest: Your request can't be completed. The meeting organizer hasn't requested a response."
        ));
        assert!(!no_response_requested("Microsoft Graph 400: ErrorInvalidRequest: something else"));
    }

    fn tmp(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("kaboome-outlook-{name}-{}-{nanos}", std::process::id()))
    }

    fn api(name: &str) -> OutlookCalendar {
        let client = MsClient { client_id: "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0".into(), tenant: "common".into() };
        OutlookCalendar::new(
            client,
            Account::PRIVATE,
            Zeroizing::new(String::new()),
            tmp(&format!("{name}-token")),
            None,
            Some("data-cal".into()),
            tmp(&format!("{name}-state")),
            TimeZone::get("Europe/Berlin").unwrap(),
        )
    }

    const GID: &str = "AAMkAGI2TG93AAA-_x=";

    fn own_event() -> RemoteEvent {
        let mut ev = RemoteEvent::new(
            "0123456789abcdefghijklmnopqrstuv".into(),
            "2026-11-02T09:00:00Z".parse().unwrap(),
            "2026-11-02T10:00:00Z".parse().unwrap(),
        );
        ev.summary = "Blocked".into();
        ev.description = "  sealed\r\npayload  \n".into();
        ev.busy = false;
        ev.private.insert("kb".into(), "blocker".into());
        ev
    }

    #[test]
    fn own_event_json_roundtrip() {
        let g = api("roundtrip");
        let ev = own_event();
        let mut v = g.to_json(&ev, true, true);
        assert_eq!((v["isReminderOn"].clone(), v["sensitivity"].clone()), (json!(false), json!("private")));
        assert!(v.get("attendees").is_none());
        // What Graph would return: its own ID, an etag, the body possibly reformatted.
        v["id"] = json!(GID);
        v["@odata.etag"] = json!("W/\"DwAAABYAAAA\"");
        v["body"]["content"] = json!("sealed payload");
        let back = g.parse_event(&v, &props_of(&v)).unwrap();
        assert_eq!(back.id, ev.id, "under the Kaboome ID");
        assert_eq!(back.description, ev.description, "description verbatim from the property");
        assert_eq!((back.start, back.end, back.busy, back.all_day), (ev.start, ev.end, false, false));
        assert_eq!(back.marker(), Some("blocker"));
        assert_eq!(back.etag, "W/\"DwAAABYAAAA\"");
        assert_eq!(v["start"], json!({ "dateTime": "2026-11-02T09:00:00", "timeZone": "UTC" }));

        let mut empty = ev.clone();
        empty.description.clear();
        let v = g.to_json(&empty, true, false);
        assert_eq!(props_of(&v).desc.as_deref(), Some(""), "an empty description stays empty");
        assert!(v.get("isReminderOn").is_none(), "only on creation");

        let v = g.to_json(&RemoteEvent { invite: true, ..ev }, true, true);
        assert_eq!((v["sensitivity"].clone(), v["responseRequested"].clone()), (json!("private"), json!(true)));
    }

    #[test]
    fn all_day_dates_use_the_local_day() {
        let g = api("allday");
        let start = jiff::civil::Date::constant(2000, 1, 1).to_zoned_datetime(g.tz.clone()).unwrap().timestamp();
        assert_eq!(g.when(start, true), json!({ "dateTime": "2000-01-01T00:00:00", "timeZone": "UTC" }));
        let t = g.parse_when(&json!({ "dateTime": "2000-01-01T00:00:00.0000000", "timeZone": "UTC" }), true);
        assert_eq!(t, Some(start));
        let (lo, hi) = window(Cal::Data, Timestamp::now());
        assert!(lo < start && start + SignedDuration::from_hours(24) < hi);
    }

    #[test]
    fn native_details_are_read() {
        let g = api("native");
        let v = json!({
            "@odata.etag": "W/\"abc\"", "id": GID, "subject": "Team sync",
            "body": { "contentType": "text", "content": "Agenda" },
            "start": { "dateTime": "2026-11-04T09:00:00.0000000", "timeZone": "UTC" },
            "end": { "dateTime": "2026-11-04T10:00:00.0000000", "timeZone": "UTC" },
            "isAllDay": false, "showAs": "tentative", "isCancelled": false, "isOrganizer": false,
            "location": { "displayName": "Room 4.12" },
            "webLink": "https://outlook.office365.com/owa/?itemid=x",
            "lastModifiedDateTime": "2026-11-01T08:00:00.1234567Z",
            "organizer": { "emailAddress": { "name": "Boss", "address": "boss@company.example" } },
            "onlineMeeting": { "conferenceId": "123", "tollNumber": "+49123456789", "joinUrl": "https://teams.microsoft.com/l/meetup-join/x" },
            "attendees": [
                { "type": "required", "status": { "response": "accepted" }, "emailAddress": { "name": "Me", "address": "me@company.example" } },
                { "type": "optional", "status": { "response": "tentativelyAccepted" }, "emailAddress": { "name": "Jane Doe", "address": "jane@company.example" } },
                { "type": "resource", "status": { "response": "none" }, "emailAddress": { "name": "Room", "address": "room@company.example" } } ]
        });
        let ev = g.parse_event(&v, &Props::default()).unwrap();
        assert_eq!(graph_id(&ev.id).as_deref(), Some(GID));
        assert_eq!(
            (ev.summary.as_str(), ev.description.as_str(), ev.location.as_str()),
            ("Team sync", "Agenda", "Room 4.12")
        );
        assert_eq!(ev.start, "2026-11-04T09:00:00Z".parse::<Timestamp>().unwrap());
        assert!(ev.busy, "tentative counts as busy");
        assert!(!ev.editable);
        assert!(!ev.organizer_self && !ev.declined, "invitation, not declined yet");
        let mut declined = v.clone();
        declined["responseStatus"] = json!({ "response": "declined" });
        assert!(g.parse_event(&declined, &Props::default()).unwrap().declined);
        assert!(ev.private.is_empty());
        assert_eq!(ev.organizer.as_deref(), Some("mailto:boss@company.example"));
        assert_eq!(ev.dial_in.id.as_deref(), Some("123"));
        assert_eq!(ev.dial_in.phones, ["+49123456789"]);
        assert_eq!(ev.conference.as_deref(), Some("https://teams.microsoft.com/l/meetup-join/x"));
        assert_eq!(ev.link.as_deref(), Some("https://outlook.office365.com/owa/?itemid=x"));
        assert_eq!(ev.updated, "2026-11-01T08:00:00.1234567Z".parse::<Timestamp>().unwrap());
        let a = &ev.attendees;
        assert_eq!(
            (a[0].status.as_str(), a[1].status.as_str(), a[2].status.as_str()),
            ("ACCEPTED", "TENTATIVE", "NEEDS-ACTION")
        );
        assert!(a[1].optional && !a[1].resource && a[2].resource);
        assert_eq!(a[1].name, "Jane Doe");

        let mut free = v.clone();
        free["showAs"] = json!("free");
        free["isCancelled"] = json!(true);
        let f = g.parse_event(&free, &Props::default()).unwrap();
        assert!(!f.busy && f.cancelled);
    }

    #[test]
    fn native_patch_only_sends_changes() {
        let g = api("patch");
        let mut cur = own_event();
        cur.private.clear();
        let mut ev = cur.clone();
        assert_eq!(g.native_patch(&ev, &cur), json!({}));
        ev.summary = "New".into();
        ev.busy = true;
        let p = g.native_patch(&ev, &cur);
        assert_eq!(p, json!({ "subject": "New", "showAs": "busy" }));
    }

    #[test]
    fn ids_roundtrip_and_never_collide() {
        for gid in [GID, "AAMkAD/+==", "abc"] {
            let n = native_id(gid).unwrap();
            assert!(n.chars().all(|c| c.is_ascii_alphanumeric() || "-_.@".contains(c)), "{n}");
            assert!(!is_own_id(&n), "{n}");
            assert_eq!(graph_id(&n).as_deref(), Some(gid));
        }
        assert_eq!(native_id("AA=").as_deref(), Some("M_AA."));
        assert!(native_id("a b").is_none() && native_id("").is_none());
        assert!(is_own_id("0123456789abcdefghijklmnopqrstuv"));
        assert!(graph_id("0123456789abcdefghijklmnopqrstuv").is_none());
        assert!(graph_id("M_a@x").is_none() && graph_id("M_").is_none());
    }

    #[test]
    fn the_property_listing_does_not_restrict_fields() {
        // With `$select=id`, Graph leaves the expanded extended properties out.
        let url = props_listing_url(
            "https://graph.microsoft.com/v1.0/me",
            window(Cal::Primary(Account::WORK), Timestamp::now()),
        );
        assert!(!url.contains("select"), "{url}");
        assert!(url.contains("expand=singleValueExtendedProperties"), "{url}");
    }

    #[test]
    fn own_events_taken_for_native_ones_are_repaired_by_a_full_listing() {
        let mut g = api("repair");
        let cal = Cal::Primary(Account::WORK);
        let own = own_event();
        let mut own_json = g.to_json(&own, true, true);
        own_json["id"] = json!("OWN1");
        let own_props = props_of(&own_json);
        own_json.as_object_mut().unwrap().remove("singleValueExtendedProperties");

        // Earlier versions: the lookup came back without properties, so "native".
        let evs =
            g.absorb(cal, vec![own_json.clone()], &[("OWN1".to_owned(), Props::default())].into(), false).unwrap();
        assert_eq!(evs[0].id, "M_OWN1");

        // The next full listing exposes it as Kaboome's again and withdraws the native copy.
        let evs = g.absorb(cal, vec![own_json.clone()], &[("OWN1".to_owned(), own_props)].into(), false).unwrap();
        let ids: Vec<(&str, bool)> = evs.iter().map(|e| (e.id.as_str(), e.cancelled)).collect();
        assert_eq!(ids, [(own.id.as_str(), false), ("M_OWN1", true)]);

        // A lookup that comes back short later does not make it native again.
        let evs = g.absorb(cal, vec![own_json], &[("OWN1".to_owned(), Props::default())].into(), true).unwrap();
        assert_eq!(g.state.graph_id_of(cal, &own.id).as_deref(), Some("OWN1"));
        assert!(!g.state.native["primary"].contains("OWN1"));
        assert_eq!(evs.len(), 1);
    }

    #[test]
    fn series_occurrences_get_their_masters_details_and_go_with_it() {
        let mut g = api("series");
        let cal = Cal::Primary(Account::PRIVATE);
        let when = |d: &str| json!({ "dateTime": d, "timeZone": "UTC" });
        let master = json!({ "id": "MASTER", "type": "seriesMaster", "@odata.etag": "W/\"m\"",
            "subject": "Daily", "showAs": "busy", "isCancelled": false, "isOrganizer": false,
            "location": { "displayName": "Room 1" }, "recurrence": { "range": { "type": "noEnd" } },
            "start": when("2026-11-02T08:00:00"), "end": when("2026-11-02T08:15:00") });
        // What delta sends for an occurrence: nothing but times and the master's ID.
        let occ = |id: &str, day: u8| {
            json!({ "id": id, "type": "occurrence", "seriesMasterId": "MASTER",
            "@odata.etag": format!("W/\"{id}\""),
            "start": when(&format!("2026-11-{day:02}T08:00:00")), "end": when(&format!("2026-11-{day:02}T08:15:00")) })
        };
        let items = g.resolve_series(vec![master.clone(), occ("OCC1", 3), occ("OCC2", 4)]).unwrap();
        assert!(g.needs_props(cal, &items, false).is_empty(), "series need no property query");
        let evs = g.absorb(cal, items, &BTreeMap::new(), false).unwrap();
        let got: Vec<(&str, &str, &str)> =
            evs.iter().map(|e| (e.id.as_str(), e.summary.as_str(), e.location.as_str())).collect();
        assert_eq!(
            got,
            [("M_OCC1", "Daily", "Room 1"), ("M_OCC2", "Daily", "Room 1")],
            "the master itself is not an event"
        );
        assert_eq!(evs[0].start, "2026-11-03T08:00:00Z".parse().unwrap());
        assert!(!evs[0].editable && evs[0].busy);

        // The series is deleted; Graph reports only the master.
        let evs = g
            .absorb(cal, vec![json!({ "id": "MASTER", "@removed": { "reason": "deleted" } })], &BTreeMap::new(), true)
            .unwrap();
        let mut gone: Vec<(&str, bool)> = evs.iter().map(|e| (e.id.as_str(), e.cancelled)).collect();
        gone.sort();
        assert_eq!(gone, [("M_MASTER", true), ("M_OCC1", true), ("M_OCC2", true)]);
        assert!(g.state.series.is_empty());
        let _ = std::fs::remove_file(&g.state_path);
    }

    #[test]
    fn delta_pages_are_absorbed() {
        let mut g = api("delta");
        g.state.relisted.insert(relist_key(Cal::Primary(Account::WORK)));
        let cal = Cal::Primary(Account::PRIVATE);
        let own = own_event();
        let mut own_json = g.to_json(&own, true, true);
        own_json["id"] = json!("OWN1");
        own_json["@odata.etag"] = json!("W/\"1\"");
        let own_props = props_of(&own_json);
        own_json.as_object_mut().unwrap().remove("singleValueExtendedProperties"); // delta has none
        let native = json!({ "id": "NAT1", "@odata.etag": "W/\"2\"", "subject": "Native",
            "start": { "dateTime": "2026-11-05T09:00:00", "timeZone": "UTC" },
            "end": { "dateTime": "2026-11-05T10:00:00", "timeZone": "UTC" } });
        let cancelled = json!({ "id": "NAT2", "isCancelled": true, "subject": "Cancelled" });

        // Full listing: everything needs a lookup; cancelled ones are left out.
        let items = vec![own_json.clone(), native.clone(), cancelled.clone()];
        assert_eq!(g.needs_props(cal, &items, false), ["OWN1", "NAT1", "NAT2"]);
        let fetched: BTreeMap<String, Props> = [
            ("OWN1".to_owned(), own_props.clone()),
            ("NAT1".to_owned(), Props::default()),
            ("NAT2".to_owned(), Props::default()),
        ]
        .into();
        let evs = g.absorb(cal, items, &fetched, false).unwrap();
        assert_eq!(evs.len(), 2);
        assert_eq!((evs[0].id.as_str(), evs[0].marker()), (own.id.as_str(), Some("blocker")));
        assert_eq!(evs[1].id, "M_NAT1");
        assert_eq!(g.state.graph_id_of(cal, &own.id).as_deref(), Some("OWN1"));

        // Incremental: known natives need no lookup; removals become tombstones under the right ID.
        let mut changed = native.clone();
        changed["subject"] = json!("Changed");
        let items = vec![
            changed,
            json!({ "id": "OWN1", "@removed": { "reason": "deleted" } }),
            json!({ "id": "NAT2", "@removed": { "reason": "deleted" } }),
            json!({ "id": "NEW1", "subject": "New" }),
        ];
        assert_eq!(g.needs_props(cal, &items, true), ["NEW1"]);
        let fetched: BTreeMap<String, Props> = [("NEW1".to_owned(), Props::default())].into();
        let evs = g.absorb(cal, items, &fetched, true).unwrap();
        let ids: Vec<(&str, bool)> = evs.iter().map(|e| (e.id.as_str(), e.cancelled)).collect();
        assert_eq!(ids, [("M_NAT1", false), (own.id.as_str(), true), ("M_NAT2", true), ("M_NEW1", false)]);
        assert_eq!(evs[1].marker(), Some("blocker"), "the tombstone carries the marker");
        assert_eq!(evs[1].etag, TOMBSTONE_ETAG);
        assert!(g.state.graph_id_of(cal, &own.id).is_none());

        // The map survives a restart.
        g.save_state().unwrap();
        let again = OutlookCalendar::new(
            g.client.clone(),
            g.account,
            Zeroizing::new(String::new()),
            g.token_path.clone(),
            None,
            None,
            g.state_path.clone(),
            g.tz.clone(),
        );
        assert_eq!(again.state, g.state);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&g.state_path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_file(&g.state_path);
    }

    /// A record `n` as Graph lists it, and what is stored with it.
    fn record(g: &OutlookCalendar, n: u8) -> (String, Value, Props) {
        let mut ev = RemoteEvent { id: format!("record{n}"), ..own_event() };
        ev.private.insert("kb".into(), "record".into());
        let gid = format!("GID{n}");
        let mut v = g.to_json(&ev, true, true);
        (v["id"], v["@odata.etag"]) = (json!(gid), json!("W/\"1\""));
        let props = props_of(&v);
        v.as_object_mut().unwrap().remove("singleValueExtendedProperties");
        (gid, v, props)
    }

    /// A full listing of the data calendar with these records.
    fn full(g: &mut OutlookCalendar, records: &[u8]) -> Vec<String> {
        let all: Vec<_> = records.iter().map(|n| record(g, *n)).collect();
        let props = all.iter().map(|(gid, _, p)| (gid.clone(), p.clone())).collect();
        let items = all.into_iter().map(|(_, v, _)| v).collect();
        g.absorb(Cal::Data, items, &props, false).unwrap().into_iter().map(|e| e.id).collect()
    }

    fn noted(g: &OutlookCalendar) -> Vec<&str> {
        g.state.gone.keys().map(String::as_str).collect()
    }

    #[test]
    fn a_full_listing_shows_what_was_deleted_since_the_last_one() {
        let mut g = api("gone");
        // The first one of a device: nothing was known, so nothing is missing.
        assert_eq!(full(&mut g, &[1, 2, 3]).len(), 3);
        assert!(noted(&g).is_empty());

        full(&mut g, &[1]);
        assert_eq!(noted(&g), ["record2", "record3"]);
        // The sync broke off before it took them in: the next listing still has them, also
        // after a restart. One that is back by then is not among them.
        g.save_state().unwrap();
        g.state = serde_json::from_slice(&std::fs::read(&g.state_path).unwrap()).unwrap();
        full(&mut g, &[1, 3]);
        assert_eq!(noted(&g), ["record2"]);

        // The calendar itself is asked again, and what it still has is no deletion.
        g.state.gone.insert("record9".into(), BTreeMap::new());
        let evs = g.state.tombstones(&["record9".to_owned()].into());
        assert_eq!(evs.len(), 1);
        assert_eq!((evs[0].id.as_str(), evs[0].cancelled, evs[0].marker()), ("record2", true, Some("record")));
        assert_eq!(evs[0].etag, TOMBSTONE_ETAG, "an edit here can bring it back");
        let _ = std::fs::remove_file(&g.state_path);
    }

    /// Nothing is left of what was known: the calendar was emptied, or the answer is wrong. This
    /// may be the last copy.
    #[test]
    fn an_empty_calendar_deletes_nothing() {
        for left in [&[][..], &[7]] {
            let mut g = api("emptied");
            full(&mut g, &[1, 2]);
            full(&mut g, left);
            assert!(noted(&g).is_empty(), "{left:?}");
            // Not later either, when there are others again.
            full(&mut g, &[7, 8]);
            full(&mut g, &[7, 8]);
            assert!(noted(&g).is_empty(), "{left:?}");
        }
    }

    /// In the other calendars entries leave the window as time goes by.
    #[test]
    fn only_records_count_as_deleted_when_they_are_missing() {
        let mut g = api("window");
        let cal = Cal::Primary(Account::PRIVATE);
        let (gid, v, p) = record(&g, 1);
        let (gid2, v2, p2) = record(&g, 2);
        g.absorb(cal, vec![v.clone(), v2], &[(gid.clone(), p.clone()), (gid2, p2)].into(), false).unwrap();
        g.absorb(cal, vec![v], &[(gid, p)].into(), false).unwrap();
        assert!(noted(&g).is_empty());
    }

    /// Deleted after it was listed and before its properties were read: the next delta says so.
    #[test]
    fn a_record_deleted_during_the_listing_is_still_recognised() {
        let mut g = api("during");
        full(&mut g, &[1, 2]);
        let ((gid1, v1, p1), (gid2, v2, _)) = (record(&g, 1), record(&g, 2));
        g.absorb(Cal::Data, vec![v1, v2], &[(gid1, p1)].into(), false).unwrap();
        assert!(noted(&g).is_empty());
        let removed = json!({ "id": gid2, "@removed": { "reason": "deleted" } });
        let evs = g.absorb(Cal::Data, vec![removed], &BTreeMap::new(), true).unwrap();
        assert_eq!((evs[0].id.as_str(), evs[0].cancelled, evs[0].marker()), ("record2", true, Some("record")));
    }

    #[test]
    fn unknown_own_ids_are_tombstones() {
        let g = api("tomb");
        let t = g.tombstone(Cal::Data, "0123456789abcdef");
        assert!(t.cancelled);
        assert_eq!(t.etag, TOMBSTONE_ETAG);
    }

    #[test]
    fn tokens_and_windows() {
        let now: Timestamp = "2026-11-04T15:30:00Z".parse().unwrap();
        let (lo, hi) = window(Cal::Primary(Account::WORK), now);
        assert_eq!(lo, "2026-10-05T00:00:00Z".parse::<Timestamp>().unwrap());
        assert_eq!(hi.duration_since(lo), SignedDuration::from_hours(24 * 430));
        let tok = DeltaToken {
            start: lo.as_second(),
            link: "https://graph.microsoft.com/v1.0/me/calendarView/delta?$deltatoken=a.b-c_d".into(),
        };
        let s = tok.encode();
        assert_eq!(DeltaToken::parse(&s), Some(tok));
        let tok = DeltaToken::parse(&s).unwrap();
        assert!(!tok.drifted(lo + SignedDuration::from_hours(24 * 7)));
        assert!(tok.drifted(lo + SignedDuration::from_hours(24 * 8)));
        assert!(DeltaToken::parse("ms1 12 https://evil.example/x").is_none(), "token only to Graph");
        assert!(DeltaToken::parse("12345").is_none(), "Google-Token");
        assert!(DeltaToken::parse("ms1 x https://graph.microsoft.com/").is_none());
        assert_eq!(window(Cal::Data, now), window(Cal::Data, now + SignedDuration::from_hours(24 * 100)));
    }

    #[test]
    fn errors_map_like_google() {
        let is = |s, c, want: ApiError| matches!(classify(s, c), Outcome::Err(e) if e == want);
        assert!(is(412, "ErrorIrresolvableConflict", ApiError::PreconditionFailed));
        assert!(is(409, "ErrorIrresolvableConflict", ApiError::PreconditionFailed));
        assert!(is(409, "ErrorFolderExists", ApiError::Conflict));
        assert!(is(410, "", ApiError::Gone));
        assert!(is(400, "SyncStateNotFound", ApiError::Gone));
        assert!(is(404, "ErrorItemNotFound", ApiError::NotFound));
        assert!(is(400, "ErrorInvalidIdMalformed", ApiError::NotFound));
        assert!(matches!(classify(429, ""), Outcome::Throttled));
        assert!(matches!(classify(401, ""), Outcome::Unauthorized));
        assert!(matches!(classify(400, "BadRequest"), Outcome::Other));
    }

    #[test]
    fn connected_only_for_its_account_and_a_chosen_calendar() {
        let mut g = api("connected");
        assert!(g.connected(Account::PRIVATE) && !g.connected(Account::WORK));
        g.calendar = Some(String::new());
        assert!(!g.connected(Account::PRIVATE));
    }
}
