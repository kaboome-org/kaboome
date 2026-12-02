//! Minimal iCalendar (RFC 5545) reader and canonical writer.
//!
//! Only what Kaboome needs: content lines, parameters, nested components,
//! line (un)folding and TEXT escaping. The writer is canonical (fixed property
//! order, deterministic folding) so that unchanged items produce identical bytes.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prop {
    pub name: String,
    pub params: Vec<(String, String)>,
    pub value: String,
}

impl Prop {
    pub fn new(name: &str, value: impl Into<String>) -> Self {
        Prop { name: name.to_owned(), params: Vec::new(), value: value.into() }
    }

    pub fn with_param(mut self, name: &str, value: &str) -> Self {
        self.params.push((name.to_owned(), value.to_owned()));
        self
    }

    pub fn param(&self, name: &str) -> Option<&str> {
        self.params.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Component {
    pub name: String,
    pub props: Vec<Prop>,
    pub children: Vec<Component>,
}

impl Component {
    pub fn new(name: &str) -> Self {
        Component { name: name.to_owned(), ..Default::default() }
    }

    pub fn prop(&self, name: &str) -> Option<&Prop> {
        self.props.iter().find(|p| p.name.eq_ignore_ascii_case(name))
    }

    pub fn value(&self, name: &str) -> Option<&str> {
        self.prop(name).map(|p| p.value.as_str())
    }

    pub fn text(&self, name: &str) -> Option<String> {
        self.value(name).map(unescape_text)
    }

    pub fn push(&mut self, prop: Prop) {
        self.props.push(prop);
    }

    pub fn push_text(&mut self, name: &str, text: &str) {
        self.props.push(Prop::new(name, escape_text(text)));
    }

    pub fn child(&self, name: &str) -> Option<&Component> {
        self.children.iter().find(|c| c.name.eq_ignore_ascii_case(name))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub msg: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&t!("ics.line", line = self.line, message = self.msg))
    }
}

impl std::error::Error for ParseError {}

fn err(line: usize, msg: impl Into<String>) -> ParseError {
    ParseError { line, msg: msg.into() }
}

/// Parses a document that must contain exactly one top-level component.
pub fn parse(input: &str) -> Result<Component, ParseError> {
    let lines = unfold(input);
    let mut stack: Vec<Component> = Vec::new();
    let mut root: Option<Component> = None;

    for (lineno, line) in lines {
        if line.is_empty() {
            continue;
        }
        let prop = parse_line(&line).map_err(|m| err(lineno, m))?;
        if prop.name.eq_ignore_ascii_case("BEGIN") {
            if root.is_some() {
                return Err(err(lineno, t!("ics.twoRoots")));
            }
            stack.push(Component::new(&prop.value.to_ascii_uppercase()));
        } else if prop.name.eq_ignore_ascii_case("END") {
            let done = stack.pop().ok_or_else(|| err(lineno, t!("ics.endWithoutBegin")))?;
            if !done.name.eq_ignore_ascii_case(&prop.value) {
                return Err(err(lineno, t!("ics.endMismatch", end = prop.value, begin = done.name)));
            }
            match stack.last_mut() {
                Some(parent) => parent.children.push(done),
                None => root = Some(done),
            }
        } else {
            let cur = stack.last_mut().ok_or_else(|| err(lineno, t!("ics.propOutside")))?;
            cur.props.push(prop);
        }
    }
    if let Some(open) = stack.last() {
        return Err(err(0, t!("ics.neverClosed", name = open.name)));
    }
    root.ok_or_else(|| err(0, t!("ics.empty")))
}

fn unfold(input: &str) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = Vec::new();
    for (i, raw) in input.split('\n').enumerate() {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(rest) = raw.strip_prefix([' ', '\t'])
            && let Some((_, last)) = out.last_mut()
        {
            last.push_str(rest);
            continue;
        }
        out.push((i + 1, raw.to_owned()));
    }
    out
}

fn parse_line(line: &str) -> Result<Prop, String> {
    // name *(";" param) ":" value — quoted parameter values may contain ':' and ';'.
    let mut in_quotes = false;
    let mut colon = None;
    for (i, c) in line.char_indices() {
        match c {
            '"' => in_quotes = !in_quotes,
            ':' if !in_quotes => {
                colon = Some(i);
                break;
            }
            _ => {}
        }
    }
    let colon = colon.ok_or_else(|| t!("ics.colon"))?;
    let (head, value) = (&line[..colon], &line[colon + 1..]);

    let mut parts = Vec::new();
    let mut start = 0;
    in_quotes = false;
    for (i, c) in head.char_indices() {
        match c {
            '"' => in_quotes = !in_quotes,
            ';' if !in_quotes => {
                parts.push(&head[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&head[start..]);

    let name = parts[0].trim();
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(t!("ics.propName", name = format!("{name:?}")));
    }
    let mut params = Vec::new();
    for p in &parts[1..] {
        let (k, v) = p.split_once('=').ok_or_else(|| t!("ics.param", param = format!("{p:?}")))?;
        params.push((k.to_ascii_uppercase(), v.trim_matches('"').to_owned()));
    }
    Ok(Prop { name: name.to_ascii_uppercase(), params, value: value.to_owned() })
}

/// Canonical property order; unknown properties follow alphabetically.
const ORDER: &[&str] = &[
    "VERSION",
    "PRODID",
    "CALSCALE",
    "UID",
    "DTSTAMP",
    "SUMMARY",
    "LOCATION",
    "DESCRIPTION",
    "DTSTART",
    "DTEND",
    "DUE",
    "RRULE",
    "EXDATE",
    "TRANSP",
    "PRIORITY",
    "STATUS",
    "RELATED-TO",
    "ORGANIZER",
    "ATTENDEE",
];

fn rank(name: &str) -> (usize, &str) {
    (ORDER.iter().position(|o| *o == name).unwrap_or(ORDER.len()), name)
}

pub fn write(c: &Component) -> String {
    let mut out = String::new();
    write_into(c, &mut out);
    out
}

fn write_into(c: &Component, out: &mut String) {
    push_folded(out, &format!("BEGIN:{}", c.name));
    let mut props: Vec<&Prop> = c.props.iter().collect();
    // Stable sort keeps the relative order of repeated properties (ATTENDEE, EXDATE…).
    props.sort_by(|a, b| rank(&a.name).cmp(&rank(&b.name)));
    for p in props {
        let mut line = p.name.clone();
        for (k, v) in &p.params {
            line.push(';');
            line.push_str(k);
            line.push('=');
            if v.contains([':', ';', ',']) {
                line.push('"');
                line.push_str(v);
                line.push('"');
            } else {
                line.push_str(v);
            }
        }
        line.push(':');
        line.push_str(&p.value);
        push_folded(out, &line);
    }
    for child in &c.children {
        write_into(child, out);
    }
    push_folded(out, &format!("END:{}", c.name));
}

/// Folds at 75 octets without splitting UTF-8 sequences, CRLF line endings.
fn push_folded(out: &mut String, line: &str) {
    let mut width = 0;
    for ch in line.chars() {
        let len = ch.len_utf8();
        if width + len > 75 {
            out.push_str("\r\n ");
            width = 1;
        }
        out.push(ch);
        width += len;
    }
    out.push_str("\r\n");
}

pub fn escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            _ => out.push(c),
        }
    }
    out
}

pub fn unescape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_with_folding_and_escaping() {
        let mut ev = Component::new("VEVENT");
        ev.push(Prop::new("UID", "abc"));
        ev.push_text("SUMMARY", "Größeres Meeting; with, special characters\nand a line break ".repeat(4).as_str());
        ev.push(Prop::new("DTSTART", "20261102T090000").with_param("TZID", "Europe/Berlin"));
        let mut cal = Component::new("VCALENDAR");
        cal.push(Prop::new("VERSION", "2.0"));
        cal.children.push(ev);

        let text = write(&cal);
        assert!(text.lines().all(|l| l.trim_end_matches('\r').len() <= 75));
        let back = parse(&text).unwrap();
        assert_eq!(write(&back), text);
        let ev = back.child("VEVENT").unwrap();
        assert!(ev.text("SUMMARY").unwrap().starts_with("Größeres Meeting; with, special characters\nand"));
        assert_eq!(ev.prop("DTSTART").unwrap().param("tzid"), Some("Europe/Berlin"));
    }

    #[test]
    fn canonical_order_is_independent_of_input_order() {
        let a = "BEGIN:VTODO\r\nSUMMARY:x\r\nUID:1\r\nPRIORITY:2\r\nEND:VTODO\r\n";
        let b = "BEGIN:VTODO\nPRIORITY:2\nUID:1\nSUMMARY:x\nEND:VTODO\n";
        assert_eq!(write(&parse(a).unwrap()), write(&parse(b).unwrap()));
    }

    #[test]
    fn rejects_broken_documents() {
        assert!(parse("BEGIN:VEVENT\nUID:1\n").is_err());
        assert!(parse("BEGIN:VEVENT\nEND:VTODO\n").is_err());
        assert!(parse("BEGIN:VEVENT\nno colon\nEND:VEVENT\n").is_err());
        assert!(parse("UID:1\n").is_err());
    }

    #[test]
    fn quoted_params_may_contain_colons() {
        let c = parse("BEGIN:VEVENT\nATTENDEE;CN=\"Doe: Jane\":mailto:j@x.de\nEND:VEVENT\n").unwrap();
        let p = c.prop("ATTENDEE").unwrap();
        assert_eq!(p.param("CN"), Some("Doe: Jane"));
        assert_eq!(p.value, "mailto:j@x.de");
    }
}
