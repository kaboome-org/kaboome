//! Between an IMAP server and the `imap` crate. The crate panics on several answers, some
//! of them quite ordinary, and a panic ends the whole app (`panic = "abort"`, #195):
//! - a warning while a folder is opened (`* NO Disk is 98% full`),
//! - a message without a date (`INTERNALDATE NIL`),
//! - a letter such as `ü` right after a code (`* OK [ALERT]über`),
//! - a result for another command than the last one.
//!
//! So only the kinds of answers get through that somebody here asks for. Warnings and news
//! about other things are left out, results of other commands end the connection, and a
//! missing date becomes an empty one: that message is not listed then, like one with an
//! unreadable date. Contents of messages come as literals (`{123}` and as many bytes) and
//! stay as they are. Nothing of what a server says is logged or put into an error.

use std::io::{BufRead, BufReader, Error, ErrorKind, Read, Result, Write};

pub(super) struct Tidy<S> {
    server: BufReader<S>,
    /// The answers so far were read; the greeting is the first.
    greeted: bool,
    /// Tag of the last command. `sending` is the line that is being sent, up to its first blank.
    tag: Vec<u8>,
    sending: Option<Vec<u8>>,
    /// Ready to be read, from `at` on.
    line: Vec<u8>,
    at: usize,
    /// Bytes of a literal that still come unchanged.
    literal: u64,
    /// The answer goes on after that literal.
    within: bool,
}

enum Kind {
    /// The result of a command, or a remark: a line of text.
    Status,
    /// What was asked for. It may contain literals.
    Data,
    Unwanted,
}

impl<S: Read + Write> Tidy<S> {
    pub(super) fn new(server: S) -> Self {
        let server = BufReader::new(server);
        Tidy {
            server,
            greeted: false,
            tag: vec![],
            sending: Some(vec![]),
            line: vec![],
            at: 0,
            literal: 0,
            within: false,
        }
    }

    /// Reads the next line that gets through; none at the end of the connection.
    fn next_line(&mut self) -> Result<()> {
        loop {
            self.line.clear();
            self.at = 0;
            self.server.read_until(b'\n', &mut self.line)?;
            if self.line.is_empty() || !std::mem::replace(&mut self.greeted, true) {
                return Ok(());
            }
            match if self.within { Kind::Data } else { self.kind()? } {
                Kind::Status => {
                    self.line.iter_mut().filter(|b| !b.is_ascii()).for_each(|b| *b = b'?');
                    return Ok(());
                }
                Kind::Data => {
                    let literal = literal(&self.line);
                    self.literal = literal.unwrap_or(0);
                    self.within = literal.is_some();
                    with_date(&mut self.line);
                    return Ok(());
                }
                Kind::Unwanted => self.skip_rest()?,
            }
        }
    }

    /// What kind of answer begins with this line.
    fn kind(&self) -> Result<Kind> {
        let mut words = self.line.split(|b| b.is_ascii_whitespace());
        let (first, second) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
        let is = |word: &[u8], list: &[&str]| list.iter().any(|k| word.eq_ignore_ascii_case(k.as_bytes()));
        Ok(match first {
            b"*" if is(second, &["OK"]) => Kind::Status,
            b"*" if is(second, &["CAPABILITY", "FLAGS", "LIST", "LSUB", "SEARCH"]) => Kind::Data,
            b"*" if !second.is_empty() && second.iter().all(u8::is_ascii_digit) => {
                let known = is(words.next().unwrap_or_default(), &["EXISTS", "RECENT", "EXPUNGE", "FETCH"]);
                if known { Kind::Data } else { Kind::Unwanted }
            }
            b"*" | b"+" => Kind::Unwanted,
            tag if !tag.is_empty() && tag == self.tag => Kind::Status,
            _ => return Err(Error::new(ErrorKind::InvalidData, "unexpected answer of the mail server")),
        })
    }

    /// Reads on to the end of an answer that is left out.
    fn skip_rest(&mut self) -> Result<()> {
        while let Some(n) = literal(&self.line) {
            std::io::copy(&mut self.server.by_ref().take(n), &mut std::io::sink())?;
            self.line.clear();
            self.server.read_until(b'\n', &mut self.line)?;
        }
        Ok(())
    }
}

impl<S: Read + Write> Read for Tidy<S> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.at == self.line.len() {
            if self.literal > 0 {
                let most = buf.len().min(usize::try_from(self.literal).unwrap_or(usize::MAX));
                let n = self.server.read(&mut buf[..most])?;
                self.literal -= n as u64;
                return Ok(n);
            }
            self.next_line()?;
        }
        let n = buf.len().min(self.line.len() - self.at);
        buf[..n].copy_from_slice(&self.line[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

impl<S: Write> Write for Tidy<S> {
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        let n = self.server.get_mut().write(buf)?;
        for &b in &buf[..n] {
            match (&mut self.sending, b) {
                (_, b'\n') => self.sending = Some(vec![]),
                (Some(tag), b' ') => {
                    self.tag = std::mem::take(tag);
                    self.sending = None;
                }
                (Some(tag), _) => tag.push(b),
                (None, _) => {}
            }
        }
        Ok(n)
    }

    fn flush(&mut self) -> Result<()> {
        self.server.get_mut().flush()
    }
}

/// How many bytes follow a line that ends in `{123}`. An empty mail has `{0}`.
fn literal(line: &[u8]) -> Option<u64> {
    let line = line.strip_suffix(b"}\r\n")?;
    let start = line.iter().rposition(|b| *b == b'{')? + 1;
    std::str::from_utf8(&line[start..]).ok()?.parse().ok()
}

fn with_date(line: &mut Vec<u8>) {
    const NONE: &[u8] = b"INTERNALDATE NIL";
    let (mut quoted, mut i) = (false, 0);
    while i < line.len() {
        match line[i] {
            b'\\' if quoted => i += 1,
            b'"' => quoted = !quoted,
            _ if !quoted && line.len() - i >= NONE.len() && line[i..i + NONE.len()].eq_ignore_ascii_case(NONE) => {
                line.splice(i + NONE.len() - 3..i + NONE.len(), *b"\"\"");
            }
            _ => {}
        }
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives its bytes in pieces of `step`, as a network may.
    struct Server<'a>(&'a [u8], usize);
    impl Read for Server<'_> {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
            let n = self.0.len().min(self.1).min(buf.len());
            buf[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }
    impl Write for Server<'_> {
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }

    const HI: &[u8] = b"* PREAUTH \xff\r\n";

    /// What comes through after the greeting, while the result of `a1` is awaited.
    fn through(text: &[u8]) -> std::result::Result<Vec<u8>, String> {
        let text = [HI, text].concat();
        let mut all = Vec::new();
        for (step, size) in [(1, 1), (3, 7), (1000, 4096)] {
            let (mut out, mut buf) = (Vec::new(), vec![0; size]);
            let mut t = Tidy::new(Server(&text, step));
            for part in [&b"a0 LOGIN a9 x\r\na"[..], b"1", b" NOOP a7", b"\r\n"] {
                t.write_all(part).unwrap();
            }
            all.push(loop {
                match t.read(&mut buf) {
                    Ok(0) => break Ok(out.split_off(HI.len())),
                    Ok(n) => out.extend_from_slice(&buf[..n]),
                    Err(e) => break Err(e.to_string()),
                }
            });
        }
        assert!(all.windows(2).all(|w| w[0] == w[1]), "however the bytes arrive");
        all.remove(0)
    }

    #[test]
    fn what_was_asked_for_stays_as_it_is() {
        let same: &[&[u8]] = &[
            b"* OK [UIDVALIDITY 7] ok\r\n* 1 EXISTS\r\n* 2 FETCH (UID 2)\r\n* 3 expunge\r\na1 NO wrong\r\n",
            b"* SEARCH 1 2\r\n* FLAGS (\\Seen)\r\n* LIST () \"/\" \"Gesendet \xc3\xbc\"\r\na1 OK done\r\n",
            b"a1 BAD no line end",
            b"",
            b"* 1 FETCH (BODY[] {17}\r\n* NO INTERNALDATE)\r\n",
            b"* 1 FETCH (BODY[] {9}\r\na7 OK \xff\r\n BODY[] {4}\r\n* NO)\r\na1 OK\r\n",
            b"* 1 FETCH (BODY[] {0}\r\n)\r\n* 1 EXISTS\r\n",
            b"* 1 FETCH (BODY[] {99}\r\nthe connection ends",
            b"* LIST () \"/\" \"INTERNALDATE NIL \\\" INTERNALDATE NIL\"\r\n",
            b"* LIST () \"/\" {x}\r\n* LIST () \"/\" {99999999999999999999999}\r\na1 OK {5}\r\n* OK {5}\r\n* 1 EXISTS\r\n",
        ];
        for text in same {
            assert_eq!(through(text).unwrap(), *text, "{}", String::from_utf8_lossy(text));
        }
    }

    #[test]
    fn what_the_crate_cannot_take_is_left_out_or_changed() {
        let cases: &[(&[u8], &[u8])] = &[
            (
                b"* NO full\r\n* 1 EXISTS\r\n* bad x\r\n* No\r\n* BYE\r\n* PREAUTH x\r\n+ go\r\na1 OK\r\n",
                b"* 1 EXISTS\r\na1 OK\r\n",
            ),
            (b"* XFOO\r\n* VANISHED 1:3\r\n* 1 XYZ\r\n*\r\n* 1\r\na1 OK\r\n", b"a1 OK\r\n"),
            (b"* METADATA \"\" (/x {8}\r\na9 OK\r\n\n /y {2}\r\n))) \r\n* 1 EXISTS\r\n", b"* 1 EXISTS\r\n"),
            (b"* OK [ALERT]\xc3\xbcber\r\na1 OK [X]\xff\r\n", b"* OK [ALERT]??ber\r\na1 OK [X]?\r\n"),
            (b"* 1 FETCH (internaldate nil UID 1)\r\n", b"* 1 FETCH (internaldate \"\" UID 1)\r\n"),
            // The contents of a mail, then the rest of the answer.
            (
                b"* 1 FETCH (BODY[] {29}\r\n* NO full\r\nINTERNALDATE NIL\r\n INTERNALDATE NIL)\r\n* NO x\r\na1 OK\r\n",
                b"* 1 FETCH (BODY[] {29}\r\n* NO full\r\nINTERNALDATE NIL\r\n INTERNALDATE \"\")\r\na1 OK\r\n",
            ),
        ];
        for (from, to) in cases {
            assert_eq!(String::from_utf8_lossy(&through(from).unwrap()), String::from_utf8_lossy(to));
        }
    }

    #[test]
    fn a_result_nobody_waits_for_ends_the_connection() {
        for text in [&b"a0 OK SECRET\r\n"[..], b"a7 OK SECRET\r\n", b"SECRET\r\n", b" SECRET\r\n", b"\r\n"] {
            let error = through(text).unwrap_err();
            assert!(!error.contains("SECRET"), "{error}");
        }
    }
}
