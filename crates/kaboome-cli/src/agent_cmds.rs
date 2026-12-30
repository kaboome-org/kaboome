//! Commands for AI harnesses working on the folder (see `data/AGENTS.md`):
//! looking things up the way Kaboome sees them, and checking edits before the
//! human reviews them. All read-only.

use std::collections::BTreeMap;

use jiff::civil::Date;
use jiff::{SignedDuration, Timestamp, ToSpan};
use kaboome_core::checklist::{self, EntryKind};
use kaboome_core::model::{Item, Task};
use kaboome_core::vault::{Change, Vault};

type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// `kb check [<file>…]`: every new or changed file in `data/` (or the given
/// ones), as Kaboome reads it. Fails if one is invalid, so a harness can loop
/// until it passes.
pub fn check(v: &Vault, files: &[String]) -> Res<()> {
    let wanted = |path: &str| {
        files.is_empty()
            || files.iter().any(|f| {
                let f = f.trim_start_matches("./").trim_start_matches("data/");
                path == f || path.ends_with(&format!("/{f}")) || f.ends_with(path)
            })
    };
    let mut bad = 0;
    let mut shown = 0;
    for c in v.review()? {
        let path = match &c {
            Change::Added(i) | Change::Modified { after: i, .. } | Change::Deleted(i) => i.rel_path(),
            Change::Invalid { path, .. } => path.clone(),
        };
        if !wanted(&path) {
            continue;
        }
        shown += 1;
        match &c {
            Change::Invalid { error, .. } => {
                bad += 1;
                println!("ERROR   {path}: {error}");
                if error.contains("colon is missing") || error.contains("Doppelpunkt fehlt") {
                    println!(
                        "  hint  every line of an .ics file is `NAME:value`. Text over several lines (DESCRIPTION) stays on one line with \\n for each line break, e.g. DESCRIPTION:Intro\\n- [ ] First step. For checklist lines use `kb lines <uid> add <text>` instead."
                    );
                }
            }
            Change::Deleted(i) => println!("ok      {path}: deleted “{}”", i.summary()),
            Change::Added(i) | Change::Modified { after: i, .. } => {
                let what = if matches!(c, Change::Added(_)) { "new" } else { "changed" };
                println!("ok      {path}: {what} {} “{}”", i.kind().as_str(), i.summary());
                if let Item::Task(t) = i {
                    for w in task_warnings(t) {
                        println!("  note  {w}");
                    }
                }
            }
        }
    }
    if shown == 0 {
        println!("No new or changed files{}.", if files.is_empty() { " in data/" } else { " among those" });
    }
    if bad > 0 {
        return Err(format!("{bad} file(s) invalid: fix them and run `kb check` again").into());
    }
    Ok(())
}

/// Hints for a valid task that is probably not what was meant.
fn task_warnings(t: &Task) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(entries) = checklist::parse(&t.description) else { return out };
    let estimated: SignedDuration = entries
        .iter()
        .filter_map(|e| match e.kind {
            EntryKind::Time { estimate, done } => Some((estimate - done).max(SignedDuration::ZERO)),
            _ => None,
        })
        .sum();
    if estimated > t.duration {
        out.push(format!(
            "the time lines add up to {} min, more than the task's effort of {} min (X-KABOOME-DURATION)",
            estimated.as_mins(),
            t.duration.as_mins()
        ));
    }
    if t.is_recurring() && entries.iter().any(|e| matches!(e.kind, EntryKind::Check { checked: true })) {
        out.push("a recurring task starts with an empty checklist every time: write `- [ ]`, not `- [x]`".into());
    }
    if entries.is_empty() && t.description.lines().any(|l| l.trim_start().starts_with("- [")) {
        out.push(
            "a line starts with `- [` but is no checklist line: write `- [ ] text`, `- [0/8] text` or `- [0/2h] text`"
                .into(),
        );
    }
    out
}

/// `kb agenda [<date>] [--days <n>]`: what is on, day by day, as Kaboome sees
/// it: events with every occurrence of recurring ones, focus and worked time,
/// tasks committed to the day, tasks due.
pub fn agenda(v: &Vault, from: Date, days: i64) -> Res<()> {
    let days = days.clamp(1, 31);
    let tz = v.tz().clone();
    let items = v.current_items()?;
    let start = from.to_zoned_datetime(tz.clone())?.timestamp();
    let end = start + SignedDuration::from_hours(24 * days);
    let hm = |t: Timestamp| t.to_zoned_datetime(tz.clone()).strftime("%H:%M").to_string();
    // (day, sort key, line)
    let mut rows: Vec<(Date, Timestamp, String)> = Vec::new();
    for item in items.values() {
        match item {
            Item::Event(e) => {
                for (s, en) in e.occurrences(&tz, start, end) {
                    let when = if e.all_day { "all day    ".to_owned() } else { format!("{}–{}", hm(s), hm(en)) };
                    let rec = if e.rrule.is_some() {
                        format!(
                            " · recurring, this occurrence starts {}",
                            s.to_zoned_datetime(tz.clone()).strftime("%Y-%m-%dT%H:%M")
                        )
                    } else {
                        String::new()
                    };
                    let foreign =
                        if e.origin == kaboome_core::model::Origin::Google { " · from Google/Outlook" } else { "" };
                    rows.push((
                        s.to_zoned_datetime(tz.clone()).date().max(from),
                        s,
                        format!(
                            "{when}  event  {} · {}{foreign}{rec} · uid={} · {}",
                            e.summary,
                            e.account,
                            e.uid,
                            item.rel_path()
                        ),
                    ));
                }
            }
            Item::Block(b) if b.end > start && b.start < end => {
                rows.push((
                    b.start.to_zoned_datetime(tz.clone()).date(),
                    b.start,
                    match &b.task_uid {
                        None => format!("{}–{}  focus  {} · {}", hm(b.start), hm(b.end), b.summary, item.rel_path()),
                        Some(task) => format!(
                            "{}–{}  worked  {} · {} · task={task} · {}",
                            hm(b.start),
                            hm(b.end),
                            b.summary,
                            b.status.as_str(),
                            item.rel_path()
                        ),
                    },
                ));
            }
            Item::Task(t) if !t.done => {
                if t.is_recurring() {
                    for (k, s, en) in t.planned_windows(&tz, start, end) {
                        let moved = if k != s { " (moved here by the human)" } else { "" };
                        rows.push((
                            s.to_zoned_datetime(tz.clone()).date().max(from),
                            s,
                            format!(
                                "{}–{}  task↻  {} · window of a recurring task{} · uid={} · {}",
                                hm(s),
                                hm(en),
                                t.summary,
                                moved,
                                t.uid,
                                item.rel_path()
                            ),
                        ));
                    }
                } else {
                    if let Some(d) = t.due.filter(|d| *d >= start && *d < end) {
                        rows.push((
                            d.to_zoned_datetime(tz.clone()).date(),
                            d,
                            format!("due {}  task   {} · uid={} · {}", hm(d), t.summary, t.uid, item.rel_path()),
                        ));
                    }
                    // Committed to a day by the human (focus time is reserved for it).
                    if let Some(day) = t.day.filter(|d| *d >= from && *d < from.checked_add(days.days()).unwrap_or(*d))
                    {
                        rows.push((
                            day,
                            start,
                            format!(
                                "day    task   {} · committed to this day · uid={} · {}",
                                t.summary,
                                t.uid,
                                item.rel_path()
                            ),
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    rows.sort();
    let mut by_day: BTreeMap<Date, Vec<String>> = BTreeMap::new();
    for (d, _, line) in rows {
        by_day.entry(d).or_default().push(line);
    }
    let mut day = from;
    for _ in 0..days {
        println!("{}", day.strftime("%a %Y-%m-%d"));
        match by_day.get(&day) {
            Some(lines) => lines.iter().for_each(|l| println!("  {l}")),
            None => println!("  (nothing)"),
        }
        day = day.tomorrow()?;
    }
    Ok(())
}

/// `kb find <words…>`: tasks and events whose title, location or notes match,
/// forgiving case, umlauts, word order, parts of words and small typos.
pub fn find(v: &Vault, query: &str) -> Res<()> {
    let tz = v.tz().clone();
    let now = Timestamp::now();
    let words: Vec<String> = norm(query).split_whitespace().map(str::to_owned).collect();
    if words.is_empty() {
        return Err("kb find <words>".into());
    }
    let mut hits: Vec<(u32, String)> = Vec::new();
    for item in v.current_items()?.values() {
        let (title, text, when) = match item {
            Item::Event(e) => {
                let next = e
                    .occurrences(
                        &tz,
                        now - SignedDuration::from_hours(24 * 30),
                        now + SignedDuration::from_hours(24 * 400),
                    )
                    .into_iter()
                    .map(|(s, _)| s)
                    .find(|s| *s >= now - SignedDuration::from_hours(12))
                    .or_else(|| (e.rrule.is_none()).then_some(e.start));
                let when = match next {
                    Some(s) => {
                        let at = s.to_zoned_datetime(tz.clone()).strftime("%a %Y-%m-%dT%H:%M").to_string();
                        if e.rrule.is_some() { format!("recurring, next {at}") } else { at }
                    }
                    None => "recurring, no future occurrence".into(),
                };
                (
                    e.summary.clone(),
                    format!("{} {} {}", e.summary, e.location, e.description),
                    format!("event · {when}"),
                )
            }
            Item::Task(t) => {
                let state = if t.done { "done" } else { "open" };
                let due = t
                    .due
                    .map(|d| format!(" · due {}", d.to_zoned_datetime(tz.clone()).strftime("%Y-%m-%dT%H:%M")))
                    .unwrap_or_default();
                let rec = if t.is_recurring() { " · recurring" } else { "" };
                (t.summary.clone(), format!("{} {}", t.summary, t.description), format!("task · {state}{due}{rec}"))
            }
            Item::State(s) => (
                s.summary.clone(),
                format!("{} {}", s.summary, s.description),
                format!("state · from {}", s.start.to_zoned_datetime(tz.clone()).strftime("%Y-%m-%d")),
            ),
            Item::Block(_) => continue,
        };
        let score = score(&words, &norm(&title), &norm(&text));
        if score > 0 {
            hits.push((score, format!("{title} · {when} · uid={} · {}", item.uid(), item.rel_path())));
        }
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    if hits.is_empty() {
        println!("Nothing found. Try fewer or other words, or `kb agenda <date>` to see a day.");
    }
    for (_, line) in hits.iter().take(12) {
        println!("{line}");
    }
    Ok(())
}

/// Lowercase, umlauts spelled out, everything but letters and digits a space.
fn norm(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().flat_map(char::to_lowercase) {
        match c {
            'ä' => out.push_str("ae"),
            'ö' => out.push_str("oe"),
            'ü' => out.push_str("ue"),
            'ß' => out.push_str("ss"),
            'é' | 'è' | 'ê' => out.push('e'),
            'á' | 'à' | 'â' => out.push('a'),
            c if c.is_alphanumeric() => out.push(c),
            _ => out.push(' '),
        }
    }
    out
}

/// Points per query word: in the title more than in the rest; whole word,
/// part of a word, or one letter off. Every word has to match somewhere.
fn score(words: &[String], title: &str, text: &str) -> u32 {
    let mut total = 0;
    for w in words {
        let in_title = word_score(w, title);
        let in_text = word_score(w, text);
        let best = (in_title * 2).max(in_text);
        if best == 0 {
            return 0;
        }
        total += best;
    }
    total
}

fn word_score(w: &str, hay: &str) -> u32 {
    let mut best = 0;
    for h in hay.split_whitespace() {
        let s = if h == w {
            3
        } else if (w.len() >= 3 && h.contains(w)) || (h.len() >= 4 && w.contains(h)) {
            2
        } else if w.len() >= 5 && h.len() >= 4 && close(w, h) {
            1
        } else {
            0
        };
        best = best.max(s);
    }
    best
}

/// One letter added, missing, swapped or wrong (Damerau distance ≤ 1).
fn close(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let mut prev2: Vec<usize> = vec![0; b.len() + 1];
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                cur[j] = cur[j].min(prev2[j - 2] + 1);
            }
        }
        prev2 = prev;
        prev = cur;
    }
    prev[b.len()] <= 1
}

/// `kb lines <uid>`: the checklist of a task or own event, numbered, with what
/// is checked off. `kb lines <uid> add <text>… | remove <n>… | check <n>… |
/// uncheck <n>…`: changes it and writes the file in `data/` (a pending change
/// for the review), always valid. The rest of the notes stays as it is.
pub fn lines(v: &Vault, uid: &str, op: Option<&str>, args: &[String]) -> Res<()> {
    let uid = kaboome_core::model::split_occurrence(uid).map_or(uid, |(series, _)| series);
    let Some(item) = v.current(uid)? else {
        // A new file, not approved yet: only its name says which item it is.
        let broken = v.review()?.into_iter().any(|c| matches!(&c, Change::Invalid { path, .. } if path.contains(uid)));
        return Err(if broken {
            format!("the file of {uid} is invalid: see `kb check`, repair it (or restore it as it was) first")
        } else {
            format!("nothing with uid={uid}; find it with `kb find <words>` or `kb agenda <date>`")
        }
        .into());
    };
    let now = Timestamp::now();
    let tz = v.tz().clone();
    let (notes, recurring, ticks, occurrence) = match &item {
        Item::Task(t) => {
            let occ = t
                .windows(&tz, now - SignedDuration::from_hours(24), now + SignedDuration::from_hours(24 * 400))
                .into_iter()
                .find(|(_, e)| *e > now)
                .map(|(s, _)| s);
            (t.description.clone(), t.is_recurring(), t.ticks.clone(), occ)
        }
        Item::Event(e) if e.origin == kaboome_core::model::Origin::Local => {
            let occ = e
                .occurrences(&tz, now - SignedDuration::from_hours(12), now + SignedDuration::from_hours(24 * 400))
                .first()
                .map(|o| o.0);
            (e.description.clone(), e.rrule.is_some(), e.ticks.clone(), occ.or(Some(e.start)))
        }
        Item::Event(_) => return Err("events from Google or Outlook cannot get a checklist here".into()),
        Item::Block(b) => match &b.task_uid {
            Some(t) => return Err(format!("this is work on task {t}: use that uid").into()),
            None => return Err("this is focus time, it has no checklist".into()),
        },
        Item::State(_) => return Err("states have no checklist".into()),
    };
    let Some(op) = op else {
        let entries = checklist::parse(&notes).map_err(|e| e.to_string())?;
        println!(
            "{} “{}”{}",
            item.kind().as_str(),
            item.summary(),
            if recurring { " (recurring: state of the current occurrence)" } else { "" }
        );
        if entries.is_empty() {
            println!("  no checklist yet: `kb lines {uid} add <text>`");
        }
        let raw: Vec<&str> = notes.lines().collect();
        for (n, e) in entries.iter().enumerate() {
            let s = checklist::state(
                e,
                &ticks,
                if matches!(item, Item::Task(_)) && !recurring { None } else { occurrence },
            );
            let state = match e.kind {
                EntryKind::Check { .. } => (if s.done { "[x]" } else { "[ ]" }).to_owned(),
                EntryKind::Count { target, .. } => format!("[{}/{target}]", s.count),
                EntryKind::Time { .. } => format!(
                    "[{} min worked, ~{} min left{}]",
                    s.worked.as_mins(),
                    s.remaining.as_mins(),
                    if s.done { ", done" } else { "" }
                ),
            };
            let text = raw[e.line].split_once("] ").map_or(e.label.as_str(), |(_, r)| r.trim());
            println!("  {}. {state} {text}", n + 1);
        }
        let taken: Vec<usize> = entries.iter().map(|e| e.line).collect();
        for (i, l) in raw.iter().enumerate() {
            if !taken.contains(&i) && !l.trim().is_empty() {
                println!("  (note) {l}");
            }
        }
        return Ok(());
    };
    let nums = || -> Res<Vec<usize>> {
        args.iter()
            .map(|a| a.trim().parse::<usize>().map_err(|_| format!("{op}: line numbers, not {a:?}").into()))
            .collect()
    };
    let mut edit = checklist::LinesEdit::default();
    match op {
        "add" => edit.add = args.to_vec(),
        "remove" => edit.remove = nums()?,
        "check" => edit.check = nums()?,
        "uncheck" => edit.uncheck = nums()?,
        other => return Err(format!("kb lines <uid> add|remove|check|uncheck …, not {other}").into()),
    }
    let new_notes = checklist::edit_lines(&notes, recurring, &edit)?;
    let item = match item {
        Item::Task(mut t) => {
            t.description = new_notes;
            Item::Task(t)
        }
        Item::Event(mut e) => {
            e.description = new_notes;
            Item::Event(e)
        }
        Item::Block(_) | Item::State(_) => unreachable!("refused above"),
    };
    v.propose_update(&item)?;
    println!("ok: {} written as a pending change. Current lines:", item.rel_path());
    lines(v, uid, None, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_matching_forgives_case_umlauts_parts_and_typos() {
        let t = norm("Zahnarzt Dr. Müller");
        assert!(score(&["zahnarzt".into()], &t, &t) > 0);
        assert!(score(&[norm("mueller")], &t, &t) > 0);
        assert!(score(&[norm("Muller")], &t, &t) > 0, "one letter off");
        assert!(score(&["zahn".into()], &t, &t) > 0, "part of a word");
        assert!(score(&["zanharzt".into()], &t, &t) > 0, "swapped letters");
        assert_eq!(score(&["friseur".into()], &t, &t), 0);
        assert_eq!(score(&["zahnarzt".into(), "friseur".into()], &t, &t), 0, "every word must match");
        assert!(score(&["zahnarzt".into()], &t, &t) > score(&["zahnarzt".into()], "", &t), "title counts more");
    }

    #[test]
    fn normalizing_lowercases_spells_out_umlauts_and_blanks_punctuation() {
        assert_eq!(norm("Größe Ärger Übung"), "groesse aerger uebung");
        assert_eq!(norm("Café à la crème"), "cafe a la creme");
        assert_eq!(norm("Dr. Müller-Lüdenscheidt, 3pm!"), "dr  mueller luedenscheidt  3pm ");
        assert_eq!(norm("STRASSE"), norm("Straße"));
    }

    #[test]
    fn close_words_differ_by_at_most_one_letter() {
        assert!(close("termin", "termin"));
        assert!(close("termin", "termine"), "one letter added");
        assert!(close("termin", "termn"), "one letter missing");
        assert!(close("termin", "temrin"), "two letters swapped");
        assert!(close("termin", "tormin"), "one letter wrong");
        assert!(!close("termin", "tormun"), "two letters wrong");
        assert!(!close("termin", "terminal"), "two letters added");
        assert!(!close("termin", "mitren"));
        assert!(close("müller", "muller"), "counts letters, not bytes");
    }

    #[test]
    fn whole_words_score_more_than_parts_and_parts_more_than_typos() {
        let hay = "zahnarzt termin";
        assert_eq!(word_score("termin", hay), 3);
        assert_eq!(word_score("zahn", hay), 2, "part of a word");
        assert_eq!(word_score("zahnarztpraxis", hay), 2, "a word of the text inside the query word");
        assert_eq!(word_score("tremin", hay), 1, "swapped letters");
        assert_eq!(word_score("friseur", hay), 0);
    }

    #[test]
    fn short_query_words_have_to_match_exactly() {
        let hay = "zahnarzt termin";
        assert_eq!(word_score("za", hay), 0, "two letters are no part match");
        assert_eq!(word_score("termi", hay), 2);
        assert_eq!(word_score("trmin", hay), 1, "five letters may be one off");
        assert_eq!(word_score("term", hay), 2);
        assert_eq!(word_score("tarm", hay), 0, "four letters may not be one off");
    }

    #[test]
    fn the_score_adds_up_over_query_words() {
        let title = norm("Zahnarzt");
        let text = norm("Zahnarzt Praxis Müller");
        let one = score(&["zahnarzt".into()], &title, &text);
        let two = score(&["zahnarzt".into(), "praxis".into()], &title, &text);
        assert_eq!(one, 6, "whole word in the title counts double");
        assert_eq!(two, 9);
        assert_eq!(score(&[], &title, &text), 0, "no words, no score");
    }

    fn task(description: &str, duration_mins: i64) -> Task {
        Task {
            uid: "t1".into(),
            account: kaboome_core::model::Account::PRIVATE,
            summary: "Write report".into(),
            description: description.into(),
            priority: 0,
            duration: SignedDuration::from_mins(duration_mins),
            earliest: None,
            due: None,
            day: None,
            block: None,
            category: String::new(),
            by: None,
            done: false,
            encrypt: true,
            rrule: None,
            goal: None,
            done_at: vec![],
            moved: vec![],
            ticks: vec![],
        }
    }

    #[test]
    fn a_plain_valid_task_gets_no_warnings() {
        assert!(task_warnings(&task("", 60)).is_empty());
        assert!(task_warnings(&task("Some notes\n- [ ] first\n- [x] second", 60)).is_empty());
        assert!(task_warnings(&task("- [0/1h] draft", 60)).is_empty(), "time lines that fit the effort");
    }

    #[test]
    fn time_lines_beyond_the_effort_are_flagged() {
        let w = task_warnings(&task("- [0/1h] draft\n- [0/45m] polish", 90));
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("105 min") && w[0].contains("90 min"), "{w:?}");
    }

    #[test]
    fn time_already_worked_does_not_count_against_the_effort() {
        assert!(task_warnings(&task("- [1h/2h] draft", 60)).is_empty());
    }

    #[test]
    fn checked_lines_in_a_recurring_task_are_flagged() {
        let mut t = task("- [x] water the plants", 15);
        t.rrule = Some("FREQ=WEEKLY".into());
        let w = task_warnings(&t);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("recurring"), "{w:?}");
        t.description = "- [ ] water the plants".into();
        assert!(task_warnings(&t).is_empty());
    }

    #[test]
    fn lines_that_only_look_like_checklist_lines_are_flagged() {
        let w = task_warnings(&task("- [maybe] something", 60));
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("no checklist line"), "{w:?}");
    }
}
