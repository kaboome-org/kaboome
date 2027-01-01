//! Older versions in a record that has hardly any room left (see `Over`).

use jiff::tz::TimeZone;

use super::*;

/// An older version whose notes are told by what differs from those of the record it is in. Long
/// ones are mostly the same in both, but too far apart for the compression to notice.
#[derive(Serialize, Deserialize)]
pub(super) struct Short {
    pub stretch: String,
    /// For one of `Over::forks`: the stretch it is from.
    pub from: Option<String>,
    path: String,
    /// Without the notes.
    ics: String,
    hlc: String,
    /// The notes: so many bytes from the start of the record's, this, and so many from their end.
    start: usize,
    middle: String,
    end: usize,
    /// Of the notes. An app that does not know this field may have changed the record's.
    sum: String,
}

fn notes_of(item: &mut Item) -> Option<&mut String> {
    match item {
        Item::Event(e) => Some(&mut e.description),
        Item::Task(t) => Some(&mut t.description),
        _ => None,
    }
}

impl Short {
    /// `None`: `known` has no notes.
    pub fn new(
        p: &dyn CryptoProvider,
        tz: &TimeZone,
        (stretch, from): (&str, Option<&str>),
        (known, hlc): &(Item, String),
        record: &Item,
    ) -> Option<Short> {
        let (mut rest, mut record) = (known.clone(), record.clone());
        let notes = std::mem::take(notes_of(&mut rest)?);
        let theirs = notes_of(&mut record).map(std::mem::take).unwrap_or_default();
        let same = |a: &mut dyn Iterator<Item = (char, char)>| -> usize {
            a.take_while(|(a, b)| a == b).map(|(c, _)| c.len_utf8()).sum()
        };
        let start = same(&mut notes.chars().zip(theirs.chars()));
        let end = same(&mut notes[start..].chars().rev().zip(theirs[start..].chars().rev()));
        Some(Short {
            stretch: stretch.to_owned(),
            from: from.map(str::to_owned),
            path: rest.rel_path(),
            ics: rest.to_ics(tz),
            hlc: hlc.clone(),
            start,
            middle: notes[start..notes.len() - end].to_owned(),
            end,
            sum: short_sum(p, &notes),
        })
    }

    pub fn whole(&self, p: &dyn CryptoProvider, tz: &TimeZone, record: &Item) -> Option<(Item, String)> {
        let mut record = record.clone();
        let theirs = notes_of(&mut record).map(std::mem::take).unwrap_or_default();
        let (start, end) = (theirs.get(..self.start)?, theirs.get(theirs.len().checked_sub(self.end)?..)?);
        let notes = format!("{start}{}{end}", self.middle);
        let mut item = Item::from_ics(&self.ics, &self.path, tz).ok()?;
        if short_sum(p, &notes) != self.sum {
            return None;
        }
        *notes_of(&mut item)? = notes;
        Some((item, self.hlc.clone()))
    }
}

fn short_sum(p: &dyn CryptoProvider, text: &str) -> String {
    data_encoding::HEXLOWER.encode(&p.sha384(text.as_bytes())[..16])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::AwsLc;

    const ICS: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:x\r\nBEGIN:VEVENT\r\nUID:x\r\n\
        DTSTART:20261102T140000Z\r\nDTEND:20261102T150000Z\r\nSUMMARY:Party\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    fn event(title: &str, notes: &str) -> Item {
        let mut item = Item::from_ics(ICS, "calendars/private/x.ics", &TimeZone::UTC).unwrap();
        let Item::Event(e) = &mut item else { unreachable!() };
        (e.summary, e.description) = (title.into(), notes.into());
        item
    }

    #[test]
    fn an_older_version_comes_back_as_it_was() {
        let tz = TimeZone::UTC;
        let long = "Ä long text. ".repeat(500);
        let now = event("New title", &format!("{long}new{long}"));
        for notes in [format!("{long}{long}"), format!("{long}ü{long}"), format!("{long}new{long}"), "".into(), long] {
            let known = (event("Old title", &notes), "1".to_owned());
            let short = Short::new(&AwsLc, &tz, ("", None), &known, &now).unwrap();
            assert!(short.middle.len() < 20, "{}", short.middle.len());
            assert_eq!(short.whole(&AwsLc, &tz, &now), Some(known));
        }
    }

    /// An app that does not know these entries may change the record's notes and leave them.
    #[test]
    fn a_version_told_by_other_notes_is_not_known() {
        let tz = TimeZone::UTC;
        let known = (event("Title", "one two three"), "1".to_owned());
        let short = Short::new(&AwsLc, &tz, ("", None), &known, &event("Title", "one 2 three")).unwrap();
        for notes in ["ten 2 three", "one 2 six", "", "öne"] {
            assert_eq!(short.whole(&AwsLc, &tz, &event("Title", notes)), None, "{notes}");
        }
    }
}
