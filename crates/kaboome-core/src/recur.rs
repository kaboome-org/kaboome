//! Expanding recurring events (RFC 5545 RRULE, the subset Google Calendar offers):
//! FREQ=DAILY|WEEKLY|MONTHLY|YEARLY with INTERVAL, COUNT, UNTIL; weekly rules
//! with BYDAY (MO,WE …); monthly rules on a day (BYMONTHDAY=3) or on the n-th
//! weekday (BYDAY=1TU, -1FR for the last). Occurrences are computed in local
//! civil time, so "every night 23:00–07:00" stays 23:00–07:00 across daylight
//! saving changes.

use jiff::civil::{DateTime, Weekday};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};

use crate::schedule::Interval;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub freq: Freq,
    pub interval: i64,
    pub count: Option<u32>,
    pub until: Option<Timestamp>,
    /// Weekly: the weekdays.
    pub by_day: Vec<Weekday>,
    /// Monthly: the n-th weekday of the month (1…5, or -1 for the last).
    pub nth_weekday: Option<(i8, Weekday)>,
    /// Monthly: this day of the month.
    pub month_day: Option<i8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

/// Upper bound on generated candidates, against rules that never match.
const MAX_STEPS: usize = 20_000;

pub fn parse(rrule: &str) -> Result<Rule, String> {
    let mut freq = None;
    let mut rule = Rule {
        freq: Freq::Daily,
        interval: 1,
        count: None,
        until: None,
        by_day: vec![],
        nth_weekday: None,
        month_day: None,
    };
    for part in rrule.trim().trim_start_matches("RRULE:").split(';').filter(|p| !p.is_empty()) {
        let (k, v) = part.split_once('=').ok_or_else(|| t!("rrule.partNoEq", part = part))?;
        match k.to_ascii_uppercase().as_str() {
            "FREQ" => {
                freq = Some(match v.to_ascii_uppercase().as_str() {
                    "DAILY" => Freq::Daily,
                    "WEEKLY" => Freq::Weekly,
                    "MONTHLY" => Freq::Monthly,
                    "YEARLY" => Freq::Yearly,
                    other => return Err(t!("rrule.freq", value = other)),
                })
            }
            "INTERVAL" => rule.interval = v.parse().ok().filter(|n| *n >= 1).ok_or_else(|| t!("rrule.interval"))?,
            "COUNT" => rule.count = Some(v.parse().ok().filter(|n| *n >= 1).ok_or_else(|| t!("rrule.count"))?),
            "UNTIL" => rule.until = Some(parse_until(v).ok_or_else(|| t!("rrule.until", value = v))?),
            "BYDAY" => {
                for d in v.split(',') {
                    let d = d.trim().to_ascii_uppercase();
                    let (num, code) = d.split_at(d.len().saturating_sub(2));
                    let day = weekday(code).ok_or_else(|| t!("rrule.byday", value = d))?;
                    if num.is_empty() {
                        rule.by_day.push(day);
                    } else {
                        let n: i8 = num.trim_start_matches('+').parse().map_err(|_| t!("rrule.byday", value = d))?;
                        if !(n == -1 || (1..=5).contains(&n)) || rule.nth_weekday.is_some() {
                            return Err(t!("rrule.byday", value = d));
                        }
                        rule.nth_weekday = Some((n, day));
                    }
                }
            }
            "BYMONTHDAY" => {
                let d: i8 =
                    v.parse().ok().filter(|d| (1..=31).contains(d)).ok_or_else(|| t!("rrule.monthDay", value = v))?;
                rule.month_day = Some(d);
            }
            "WKST" => {}
            other => return Err(t!("rrule.part", part = other)),
        }
    }
    rule.freq = freq.ok_or_else(|| t!("rrule.freqMissing"))?;
    if !rule.by_day.is_empty() && rule.freq != Freq::Weekly {
        return Err(t!("rrule.bydayWeekly"));
    }
    if (rule.nth_weekday.is_some() || rule.month_day.is_some()) && rule.freq != Freq::Monthly
        || rule.nth_weekday.is_some() && rule.month_day.is_some()
    {
        return Err(t!("rrule.monthlyOnly"));
    }
    Ok(rule)
}

fn weekday(code: &str) -> Option<Weekday> {
    Some(match code {
        "MO" => Weekday::Monday,
        "TU" => Weekday::Tuesday,
        "WE" => Weekday::Wednesday,
        "TH" => Weekday::Thursday,
        "FR" => Weekday::Friday,
        "SA" => Weekday::Saturday,
        "SU" => Weekday::Sunday,
        _ => return None,
    })
}

/// The `n`-th `day` of a month (`-1` = the last), if the month has one.
pub fn nth_weekday_of_month(year: i16, month: i8, n: i8, day: Weekday) -> Option<jiff::civil::Date> {
    jiff::civil::Date::new(year, month, 1).ok()?.nth_weekday_of_month(n, day).ok()
}

/// Description in the UI language, like Google Calendar's: "Weekly on Tuesday",
/// "Monthly on the first Tuesday", "Every 2 weeks on Monday, Wednesday, until 31.12.2026".
/// `start` (local) is needed for rules that repeat the start's day or date.
pub fn describe(rrule: &str, start: Timestamp, tz: &TimeZone) -> String {
    let Ok(r) = parse(rrule) else { return rrule.to_owned() };
    let s = start.to_zoned_datetime(tz.clone());
    let n = r.interval;
    let names = t!("date.weekdays");
    let day_name = |d: Weekday| names.split(',').nth(d.to_monday_zero_offset() as usize).unwrap_or_default().to_owned();
    let workweek = [Weekday::Monday, Weekday::Tuesday, Weekday::Wednesday, Weekday::Thursday, Weekday::Friday];
    let mut out = match r.freq {
        Freq::Daily if n == 1 => t!("rrule.daily"),
        Freq::Daily => t!("rrule.everyDays", n = n),
        Freq::Weekly if n == 1 && r.by_day.len() == 5 && workweek.iter().all(|d| r.by_day.contains(d)) => {
            t!("rrule.weekdays")
        }
        Freq::Weekly => {
            let mut days = if r.by_day.is_empty() { vec![s.weekday()] } else { r.by_day.clone() };
            days.sort_by_key(|d| d.to_monday_zero_offset());
            let days = days.into_iter().map(day_name).collect::<Vec<_>>().join(", ");
            if n == 1 { t!("rrule.weeklyOn", days = days) } else { t!("rrule.everyWeeksOn", n = n, days = days) }
        }
        Freq::Monthly => {
            let on = match (r.nth_weekday, r.month_day) {
                (Some((k, d)), _) => t!("rrule.onNth", nth = ordinal(k), day = day_name(d)),
                (None, Some(d)) => t!("rrule.onDay", day = d),
                (None, None) => t!("rrule.onDay", day = s.day()),
            };
            if n == 1 { t!("rrule.monthlyOn", on = on) } else { t!("rrule.everyMonthsOn", n = n, on = on) }
        }
        Freq::Yearly => {
            let date = month_day(&s);
            if n == 1 { t!("rrule.yearlyOn", date = date) } else { t!("rrule.everyYearsOn", n = n, date = date) }
        }
    };
    if let Some(c) = r.count {
        out.push_str(&t!("rrule.times", n = c));
    }
    if let Some(u) = r.until {
        // UNTIL from a date is the end of that day; show the day itself.
        // UNTIL is kept in UTC (see parse_until), so its day is the UTC day.
        let last = (u - jiff::SignedDuration::from_secs(1)).to_zoned_datetime(TimeZone::UTC);
        out.push_str(&t!("rrule.until.text", date = last.strftime(&t!("date.format"))));
    }
    out
}

/// "first", "second" … "last" in the UI language.
fn ordinal(n: i8) -> String {
    let words = t!("rrule.ordinals");
    let words: Vec<&str> = words.split(',').collect();
    let i = if n < 0 { 5 } else { (n - 1).clamp(0, 4) as usize };
    words[i].to_owned()
}

/// "November 3" / "3. November"
fn month_day(z: &jiff::ZonedDateTime) -> String {
    let months = t!("date.months");
    let month = months.split(',').nth(z.month() as usize - 1).unwrap_or_default();
    t!("date.monthDay", month = month, day = z.day())
}

fn parse_until(v: &str) -> Option<Timestamp> {
    if let Some(utc) = v.strip_suffix('Z') {
        return DateTime::strptime("%Y%m%dT%H%M%S", utc)
            .ok()?
            .to_zoned_datetime(TimeZone::UTC)
            .ok()
            .map(|z| z.timestamp());
    }
    // A bare date means "through the end of that day" (UTC, close enough for UNTIL).
    let d = jiff::civil::Date::strptime("%Y%m%d", v).ok()?;
    d.tomorrow().ok()?.to_zoned_datetime(TimeZone::UTC).ok().map(|z| z.timestamp())
}

/// All occurrences of an event (`start`..`end`, repeating by `rule`) that overlap `from`..`to`.
pub fn occurrences(
    rule: &Rule,
    start: Timestamp,
    end: Timestamp,
    tz: &TimeZone,
    from: Timestamp,
    to: Timestamp,
) -> Vec<Interval> {
    let s0 = start.to_zoned_datetime(tz.clone()).datetime();
    let e0 = end.to_zoned_datetime(tz.clone()).datetime();
    let at = |dt: DateTime| dt.to_zoned_datetime(tz.clone()).ok().map(|z| z.timestamp());

    let mut out = Vec::new();
    let mut produced = 0u32;
    let weekly_days: Vec<Weekday> =
        if rule.freq == Freq::Weekly && !rule.by_day.is_empty() { rule.by_day.clone() } else { vec![] };
    // Monday of the first week, for BYDAY rules.
    let week0 = s0.date().checked_sub((s0.date().weekday().to_monday_zero_offset() as i64).days()).ok();

    for step in 0..MAX_STEPS as i64 {
        let n = step * rule.interval;
        // Candidate starts for this step (several for weekly BYDAY).
        let candidates: Vec<(DateTime, DateTime)> = match rule.freq {
            Freq::Weekly if !weekly_days.is_empty() => {
                let Some(w0) = week0 else { break };
                let Ok(monday) = w0.checked_add((n * 7).days()) else { break };
                let mut days: Vec<i64> = weekly_days.iter().map(|d| d.to_monday_zero_offset() as i64).collect();
                days.sort();
                days.dedup();
                days.iter()
                    .filter_map(|off| {
                        let date = monday.checked_add(off.days()).ok()?;
                        let shift = date.since(s0.date()).ok()?;
                        Some((s0.checked_add(shift).ok()?, e0.checked_add(shift).ok()?))
                    })
                    .filter(|(s, _)| *s >= s0)
                    .collect()
            }
            Freq::Monthly if rule.nth_weekday.is_some() || rule.month_day.is_some() => {
                let Ok(month) = s0.date().first_of_month().checked_add(n.months()) else { break };
                let date = match (rule.nth_weekday, rule.month_day) {
                    (Some((k, d)), _) => nth_weekday_of_month(month.year(), month.month(), k, d),
                    (None, Some(d)) => jiff::civil::Date::new(month.year(), month.month(), d).ok(),
                    (None, None) => unreachable!("checked above"),
                };
                date.and_then(|date| {
                    let shift = date.since(s0.date()).ok()?;
                    Some((s0.checked_add(shift).ok()?, e0.checked_add(shift).ok()?))
                })
                .filter(|(s, _)| *s >= s0)
                .into_iter()
                .collect()
            }
            freq => {
                let span = match freq {
                    Freq::Daily => n.days(),
                    Freq::Weekly => (n * 7).days(),
                    Freq::Monthly => n.months(),
                    Freq::Yearly => n.years(),
                };
                match (s0.checked_add(span), e0.checked_add(span)) {
                    // Monthly on the 31st etc.: months without that day are skipped, as RFC 5545 says.
                    (Ok(s), Ok(e)) if freq != Freq::Monthly || s.day() == s0.day() => vec![(s, e)],
                    (Ok(_), Ok(_)) => vec![],
                    _ => break,
                }
            }
        };
        for (cs, ce) in candidates {
            let (Some(s), Some(e)) = (at(cs), at(ce)) else { continue };
            if rule.until.is_some_and(|u| s > u) || rule.count.is_some_and(|c| produced >= c) {
                return out;
            }
            produced += 1;
            if s >= to {
                return out;
            }
            if e > from {
                out.push((s, e));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn berlin() -> TimeZone {
        TimeZone::get("Europe/Berlin").unwrap()
    }

    fn local(s: &str) -> Timestamp {
        s.parse::<DateTime>().unwrap().to_zoned_datetime(berlin()).unwrap().timestamp()
    }

    fn occ(rrule: &str, start: &str, end: &str, from: &str, to: &str) -> Vec<(String, String)> {
        let tz = berlin();
        occurrences(&parse(rrule).unwrap(), local(start), local(end), &tz, local(from), local(to))
            .into_iter()
            .map(|(s, e)| {
                (
                    s.to_zoned_datetime(tz.clone()).strftime("%a %d.%m %H:%M").to_string(),
                    e.to_zoned_datetime(tz.clone()).strftime("%a %d.%m %H:%M").to_string(),
                )
            })
            .collect()
    }

    #[test]
    fn nightly_sleep_keeps_local_times_across_dst() {
        // DST ends on 2026-10-25 in Berlin.
        let o = occ("FREQ=DAILY", "2026-10-23T23:00", "2026-10-24T07:00", "2026-10-24T12:00", "2026-10-26T12:00");
        assert_eq!(
            o,
            vec![
                ("Sat 24.10 23:00".into(), "Sun 25.10 07:00".into()),
                ("Sun 25.10 23:00".into(), "Mon 26.10 07:00".into()),
            ]
        );
    }

    #[test]
    fn occurrence_running_into_the_window_counts() {
        let o = occ("FREQ=DAILY", "2026-11-01T23:00", "2026-11-02T07:00", "2026-11-03T06:00", "2026-11-03T08:00");
        assert_eq!(o, vec![("Mon 02.11 23:00".into(), "Tue 03.11 07:00".into())]);
    }

    #[test]
    fn weekdays_count_until_and_interval() {
        let o = occ(
            "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR",
            "2026-11-04T12:00",
            "2026-11-04T13:00",
            "2026-11-01T00:00",
            "2026-11-10T00:00",
        );
        let days: Vec<_> = o.iter().map(|(s, _)| s[..9].to_owned()).collect();
        assert_eq!(days, ["Wed 04.11", "Thu 05.11", "Fri 06.11", "Mon 09.11"]);

        assert_eq!(
            occ("FREQ=DAILY;COUNT=2", "2026-11-02T09:00", "2026-11-02T10:00", "2026-11-01T00:00", "2026-12-01T00:00")
                .len(),
            2
        );
        assert_eq!(
            occ(
                "FREQ=DAILY;UNTIL=20261104",
                "2026-11-02T09:00",
                "2026-11-02T10:00",
                "2026-11-01T00:00",
                "2026-12-01T00:00"
            )
            .len(),
            3
        );
        assert_eq!(
            occ(
                "FREQ=WEEKLY;INTERVAL=2",
                "2026-11-02T09:00",
                "2026-11-02T10:00",
                "2026-11-01T00:00",
                "2026-12-01T00:00"
            )
            .len(),
            3
        );
    }

    #[test]
    fn monthly_on_the_31st_skips_short_months() {
        let o = occ("FREQ=MONTHLY", "2026-01-31T10:00", "2026-01-31T11:00", "2026-01-01T00:00", "2026-06-01T00:00");
        let days: Vec<_> = o.iter().map(|(s, _)| s[4..9].to_owned()).collect();
        assert_eq!(days, ["31.01", "31.03", "31.05"]);
    }

    #[test]
    fn descriptions_like_google_calendar() {
        // English is the default language. The start is Tuesday, 3 November 2026.
        let d = |r: &str| describe(r, local("2026-11-03T10:00"), &berlin());
        assert_eq!(d("FREQ=DAILY"), "Daily");
        assert_eq!(d("FREQ=WEEKLY;BYDAY=TU"), "Weekly on Tuesday");
        assert_eq!(d("FREQ=WEEKLY"), "Weekly on Tuesday");
        assert_eq!(d("FREQ=MONTHLY;BYDAY=1TU"), "Monthly on the first Tuesday");
        assert_eq!(d("FREQ=MONTHLY;BYDAY=-1TU"), "Monthly on the last Tuesday");
        assert_eq!(d("FREQ=MONTHLY"), "Monthly on day 3");
        assert_eq!(d("FREQ=YEARLY"), "Annually on November 3");
        assert_eq!(d("FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR"), "Every weekday (Monday to Friday)");
        assert_eq!(d("FREQ=WEEKLY;INTERVAL=2;BYDAY=WE,MO"), "Every 2 weeks on Monday, Wednesday");
        assert_eq!(d("FREQ=DAILY;COUNT=3"), "Daily, 3 times");
        assert_eq!(d("FREQ=WEEKLY;BYDAY=TU;UNTIL=20261231"), "Weekly on Tuesday, until 2026-12-31");
    }

    #[test]
    fn monthly_on_the_nth_and_last_weekday() {
        let first = occ(
            "FREQ=MONTHLY;BYDAY=1TU",
            "2026-11-03T10:00",
            "2026-11-03T11:00",
            "2026-11-01T00:00",
            "2027-02-01T00:00",
        );
        let days: Vec<_> = first.iter().map(|(s, _)| s[..9].to_owned()).collect();
        assert_eq!(days, ["Tue 03.11", "Tue 01.12", "Tue 05.01"]);

        let last = occ(
            "FREQ=MONTHLY;BYDAY=-1FR",
            "2026-11-27T10:00",
            "2026-11-27T11:00",
            "2026-11-01T00:00",
            "2027-02-01T00:00",
        );
        let days: Vec<_> = last.iter().map(|(s, _)| s[..9].to_owned()).collect();
        assert_eq!(days, ["Fri 27.11", "Fri 25.12", "Fri 29.01"]);

        // A fifth Thursday only exists in some months.
        let fifth = occ(
            "FREQ=MONTHLY;BYDAY=5TH",
            "2026-10-29T10:00",
            "2026-10-29T11:00",
            "2026-10-01T00:00",
            "2027-02-01T00:00",
        );
        let days: Vec<_> = fifth.iter().map(|(s, _)| s[..9].to_owned()).collect();
        assert_eq!(days, ["Thu 29.10", "Thu 31.12"]);

        let day = occ(
            "FREQ=MONTHLY;BYMONTHDAY=15;COUNT=2",
            "2026-11-15T10:00",
            "2026-11-15T11:00",
            "2026-11-01T00:00",
            "2027-03-01T00:00",
        );
        assert_eq!(day.len(), 2);
    }

    #[test]
    fn unsupported_rules_are_rejected() {
        assert!(parse("FREQ=HOURLY").is_err());
        assert!(parse("FREQ=WEEKLY;BYDAY=1MO").is_err());
        assert!(parse("FREQ=MONTHLY;BYDAY=6MO").is_err());
        assert!(parse("FREQ=MONTHLY;BYDAY=1MO;BYMONTHDAY=3").is_err());
        assert!(parse("INTERVAL=2").is_err());
        assert!(parse("FREQ=DAILY;BYSETPOS=1").is_err());
    }
}
