//! Between an IMAP server and the `imap` crate. The crate panics on several answers, some
//! of them quite ordinary, and a panic ends the whole app (`panic = "abort"`, #195):
//! - a warning while a folder is opened (`* NO Disk is 98% full`),
//! - a message without a date (`INTERNALDATE NIL`),
//! - a letter such as `ü` right after a code (`* OK [ALERT]über`),
//! - a result for another command than the last one,
//! - brackets nested by the hundred, which the crate reads with a function that calls itself.
//!
//! So only the kinds of answers get through that somebody here asks for. Warnings and news
//! about other things are left out, results of other commands end the connection, and a
//! missing date becomes an empty one: that message is not listed then, like one with an
//! unreadable date. Contents of messages come as literals (`{123}` and as many bytes) and
//! stay as they are. A line that ends inside quotes ends the connection: the crate would read
//! on there, and take for an answer what looks like a literal here. Nothing of what a server says is logged or put into an error.

use std::io::{BufRead, BufReader, Error, ErrorKind, Read, Result, Write};
use std::time::{Duration, Instant};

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
    /// Brackets that are open in this answer.
    depth: usize,
    /// Literals in this answer so far.
    literals: usize,
    /// Bytes of this answer so far that were no literal.
    around: usize,
    /// How much may still come for this command.
    left: u64,
    /// After an error nothing more comes through or is sent. Whoever goes on with the
    /// connection must not get with the next command what was refused with this one.
    broken: bool,
}

/// Brackets within brackets in one answer. What Kaboome asks for needs three.
const DEEPEST: usize = 50;
/// Literals in one answer. What Kaboome asks for has one, and texts may come as such. The
/// crate starts over after each of them, so thousands would take it minutes.
const LITERALS: usize = 100;
/// Bytes of an answer before a literal. The crate reads them again with every line of the
/// literal. A header or a structure has some hundred.
const AROUND: usize = 1024 * 1024;
/// For one connection: the check for mail runs within the sync of the calendars. It goes on
/// next time where it stopped.
const PATIENCE: Duration = Duration::from_secs(300);
/// Bytes a server may send for one command. Only the first `MAX_BYTES` of a mail are asked
/// for, but some servers may send all of it.
const MOST: u64 = 128 * 1024 * 1024;

/// Ends the connection after a while, so that a server cannot send one byte after the other,
/// each just before the read timeout. It belongs right around the socket: TLS asks that again
/// and again within a single `read`, until a whole record or handshake is there.
pub(super) struct Patient<S> {
    server: S,
    until: Instant,
}

impl<S> Patient<S> {
    pub(super) fn new(server: S) -> Self {
        Self::until(server, Instant::now() + PATIENCE)
    }

    fn until(server: S, until: Instant) -> Self {
        Patient { server, until }
    }

    fn in_time(&mut self) -> Result<&mut S> {
        if Instant::now() >= self.until { Err(ErrorKind::TimedOut.into()) } else { Ok(&mut self.server) }
    }
}

impl<S: Read> Read for Patient<S> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        self.in_time()?.read(buf)
    }
}

impl<S: Write> Write for Patient<S> {
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        self.in_time()?.write(buf)
    }

    fn flush(&mut self) -> Result<()> {
        self.in_time()?.flush()
    }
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
        Tidy {
            server: BufReader::new(server),
            greeted: false,
            tag: vec![],
            sending: Some(vec![]),
            line: vec![],
            at: 0,
            literal: 0,
            within: false,
            depth: 0,
            literals: 0,
            around: 0,
            left: MOST,
            broken: false,
        }
    }

    /// Reads the next line that gets through; none at the end of the connection.
    fn next_line(&mut self) -> Result<()> {
        loop {
            self.at = 0;
            self.read_line()?;
            if self.line.is_empty() || !std::mem::replace(&mut self.greeted, true) {
                return Ok(());
            }
            match if self.within { Kind::Data } else { self.kind()? } {
                Kind::Status => {
                    self.line.iter_mut().filter(|b| !b.is_ascii()).for_each(|b| *b = b'?');
                    return Ok(());
                }
                Kind::Data => {
                    if !self.within {
                        (self.depth, self.literals, self.around) = (0, 0, 0);
                    }
                    check(&mut self.line, &mut self.depth)?;
                    let literal = literal(&self.line);
                    self.literal = literal.unwrap_or(0);
                    self.within = literal.is_some();
                    self.literals += usize::from(self.within);
                    self.around += self.line.len();
                    if self.literals > LITERALS || self.within && self.around > AROUND {
                        return Err(unexpected());
                    }
                    return Ok(());
                }
                Kind::Unwanted => self.skip_rest()?,
            }
        }
    }

    /// Up to and with the next line break.
    fn read_line(&mut self) -> Result<()> {
        self.line.clear();
        let n = self.server.by_ref().take(self.left).read_until(b'\n', &mut self.line)?;
        self.spend(n as u64)
    }

    fn spend(&mut self, bytes: u64) -> Result<()> {
        self.left -= bytes;
        if self.left == 0 { Err(unexpected()) } else { Ok(()) }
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
            _ => return Err(unexpected()),
        })
    }

    /// Reads on to the end of an answer that is left out.
    fn skip_rest(&mut self) -> Result<()> {
        while let Some(n) = literal(&self.line) {
            let n = std::io::copy(&mut self.server.by_ref().take(n.min(self.left)), &mut std::io::sink())?;
            self.spend(n)?;
            self.read_line()?;
        }
        Ok(())
    }
}

impl<S: Read + Write> Read for Tidy<S> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        if self.broken {
            return Err(unexpected());
        }
        let result = self.pass_on(buf);
        self.broken = result.as_ref().is_err_and(|e| e.kind() != ErrorKind::Interrupted);
        result
    }
}

impl<S: Read + Write> Tidy<S> {
    fn pass_on(&mut self, buf: &mut [u8]) -> Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.at == self.line.len() {
            if self.literal > 0 {
                let most = buf.len().min(usize::try_from(self.literal.min(self.left)).unwrap_or(usize::MAX));
                let n = self.server.read(&mut buf[..most])?;
                self.literal -= n as u64;
                self.spend(n as u64)?;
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
        // The crate may give up in the middle of an answer. Its rest, perhaps the contents of
        // a mail, would then be read as the answer to this command.
        let unread = self.literal > 0 || self.within || self.at < self.line.len();
        self.broken |= unread && self.sending.is_some() && !buf.is_empty();
        if self.broken {
            return Err(unexpected());
        }
        let n = self.server.get_mut().write(buf)?;
        for &b in &buf[..n] {
            match (&mut self.sending, b) {
                (_, b'\n') => self.sending = Some(vec![]),
                (Some(tag), b' ') => {
                    self.tag = std::mem::take(tag);
                    self.left = MOST;
                    self.sending = None;
                }
                (Some(tag), _) => tag.push(b),
                (None, _) => {}
            }
        }
        Ok(n)
    }

    fn flush(&mut self) -> Result<()> {
        if self.broken { Err(unexpected()) } else { self.server.get_mut().flush() }
    }
}

/// How many bytes follow a line that ends in `{123}`. An empty mail has `{0}`.
fn literal(line: &[u8]) -> Option<u64> {
    let line = line.strip_suffix(b"}\r\n")?;
    let start = line.iter().rposition(|b| *b == b'{')? + 1;
    std::str::from_utf8(&line[start..]).ok()?.parse().ok()
}

/// Without anything of what the server said.
fn unexpected() -> Error {
    Error::new(ErrorKind::InvalidData, "unexpected answer of the mail server")
}

/// Goes through a line of an answer like the crate: finds an end inside quotes and brackets
/// nested too deep, and gives a missing date an empty text.
fn check(line: &mut Vec<u8>, depth: &mut usize) -> Result<()> {
    const NONE: &[u8] = b"INTERNALDATE NIL";
    let (mut quoted, mut i) = (false, 0);
    while i < line.len() {
        match line[i] {
            b'\\' if quoted => i += 1,
            b'"' => quoted = !quoted,
            _ if quoted => {}
            b'(' => *depth += 1,
            b')' => *depth = depth.saturating_sub(1),
            _ if line.len() - i >= NONE.len() && line[i..i + NONE.len()].eq_ignore_ascii_case(NONE) => {
                line.splice(i + NONE.len() - 3..i + NONE.len(), *b"\"\"");
            }
            _ => {}
        }
        if *depth > DEEPEST {
            return Err(unexpected());
        }
        i += 1;
    }
    if quoted { Err(unexpected()) } else { Ok(()) }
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
    fn an_answer_the_crate_would_read_differently_ends_the_connection() {
        let deep = |n: usize| [b"* 1 FETCH ", &b"(".repeat(n)[..], &b")".repeat(n)[..], b"\r\na1 OK\r\n"].concat();
        assert!(through(&deep(DEEPEST)).is_ok() && through(&deep(DEEPEST + 1)).is_err());
        // Over several lines, but anew for each answer.
        let step = b"(((((((((( {1}\r\nx".repeat(6);
        assert!(through(&[b"* 1 FETCH ", &step[..], b"\r\n"].concat()).is_err());
        assert!(through(&b"* 1 FETCH ((((((((((\r\n".repeat(60)).is_ok());
        // Brackets in quotes and in the contents of a mail do not count.
        let many = b"(".repeat(99);
        let shown = [b"* 1 FETCH (\"", &many[..], b"\" {99}\r\n", &many[..], b")\r\n"].concat();
        assert_eq!(through(&shown).unwrap(), shown);
        for text in [
            &b"* LIST () \"/\" \"x{3}\r\nabc\"\r\n"[..],
            b"* LIST () \"/\" \"a\\\"\r\n",
            b"* LIST () \"/\" \"a\\\r\n",
            b"* 1 FETCH (X {1}\r\nx \"\r\n",
        ] {
            assert!(through(text).is_err(), "{}", String::from_utf8_lossy(text));
        }
    }

    #[test]
    fn a_command_within_an_answer_ends_the_connection() {
        for (text, read) in [
            (&b"* 1 FETCH (X {12}\r\na9 OK boo\r\n)\r\n"[..], 19),
            (b"* 1 FETCH (X {12}\r\na9 OK boo\r\n)\r\n", 25),
            (b"* 1 FETCH (X {0}\r\n)\r\n", 18),
            (b"* 1 EXISTS\r\n", 5),
        ] {
            let mut t = Tidy::new(Server(text, 1000));
            t.greeted = true;
            // One command in several pieces is one.
            for part in [&b"a1"[..], b" X", b"\r\n"] {
                t.write_all(part).unwrap();
            }
            t.read_exact(&mut vec![0; read]).unwrap();
            assert!(t.write_all(b"a2 X\r\n").is_err() && t.read(&mut [0; 99]).is_err());
        }
        // Read to its end, it is no hindrance.
        let mut t = Tidy::new(Server(b"* 1 FETCH (X {2}\r\nab)\r\na1 OK\r\n", 1000));
        (t.greeted, t.tag) = (true, b"a1".to_vec());
        t.read_to_end(&mut vec![]).unwrap();
        t.write_all(b"a2 X\r\n").unwrap();
    }

    /// Says the same for ever, and counts.
    struct Endless(&'static [u8], usize);
    impl Read for Endless {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
            for b in buf.iter_mut() {
                *b = self.0[self.1 % self.0.len()];
                self.1 += 1;
            }
            Ok(buf.len())
        }
    }
    impl Write for Endless {
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_server_cannot_fill_the_memory() {
        let literal = b"* 1 FETCH (BODY[] {4294967295}\r\n";
        for said in [&b"x"[..], b"* 1 EXISTS\r\n", b"* XFOO\r\n", literal, b"* XFOO {4294967295}\r\n"] {
            let mut t = Tidy::new(Endless(said, 0));
            t.write_all(b"a1 X\r\n").unwrap();
            // As if nearly all of it had come.
            t.left = 100_000;
            assert!(std::io::copy(&mut t, &mut std::io::sink()).is_err());
            assert!(t.server.get_ref().1 <= 100_000 + 64 * 1024);
        }
        let mut t = Tidy::new(Server(b"", 1));
        t.left = 1;
        t.write_all(b"a2 X\r\n").unwrap();
        assert_eq!(t.left, MOST, "anew for each command");
    }

    /// The crate reads an answer from its beginning again after each literal.
    #[test]
    fn many_tiny_literals_end_the_connection() {
        let many = |n: usize| [b"* 1 FETCH (UID 1 ", &b"X {1}\r\nx ".repeat(n)[..], b")\r\n"].concat();
        assert!(through(&many(LITERALS)).is_ok() && through(&many(LITERALS + 1)).is_err());
        assert!(through(&many(LITERALS / 2).repeat(9)).is_ok(), "anew for each answer");
    }

    #[test]
    fn a_long_beginning_before_a_literal_ends_the_connection() {
        let long = |n: usize| [b"* 1 FETCH (X \"", &b"x".repeat(n)[..], b"\" Y {1}\r\ny)\r\n"].concat();
        assert!(through(&long(AROUND / 2).repeat(3)).is_ok(), "anew for each answer");
        assert!(through(&long(AROUND)).is_err());
        // Without a literal it is read once: many numbers of new mails.
        assert!(through(&[b"* SEARCH", &b" 1234567".repeat(AROUND / 4)[..], b"\r\n"].concat()).is_ok());
    }

    /// With the real TLS client. Within a record and in the handshake it reads on by itself.
    #[test]
    fn a_connection_ends_after_a_while() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            // The head of a record of 16 KiB, then one byte after the other.
            let mut sent = s.write_all(&[22, 3, 3, 0x40, 0]);
            for _ in 0..500 {
                if sent.is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
                sent = s.write_all(b"x");
            }
        });
        let socket = std::net::TcpStream::connect(address).unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let begun = Instant::now();
        let tls = super::super::secure("mail.invalid", Patient::until(socket, begun + Duration::from_millis(200)));
        let mut t = Tidy::new(tls.unwrap());
        assert_eq!(t.read(&mut [0; 99]).unwrap_err().kind(), ErrorKind::TimedOut);
        assert!(begun.elapsed() < Duration::from_secs(2), "{:?}", begun.elapsed());
        assert!(t.write_all(b"a2 X\r\n").is_err(), "and there is no next command");
        drop(t);
        server.join().unwrap();
        assert!(Patient::new(()).until > Instant::now() + PATIENCE / 2);
    }

    #[test]
    fn a_result_nobody_waits_for_ends_the_connection() {
        for text in [&b"a0 OK SECRET\r\n"[..], b"a7 OK SECRET\r\n", b"SECRET\r\n", b" SECRET\r\n", b"\r\n"] {
            let error = through(text).unwrap_err();
            assert!(!error.contains("SECRET"), "{error}");
            let all = [HI, text, b"* 1 EXISTS\r\n"].concat();
            let mut t = Tidy::new(Server(&all, 1000));
            t.write_all(b"a1 X\r\n").unwrap();
            assert_eq!(t.read(&mut [0; 99]).unwrap(), HI.len());
            for _ in 0..3 {
                assert!(t.read(&mut [0; 99]).is_err(), "and nothing comes after it");
                assert!(t.write_all(b"a2 X\r\n").is_err() && t.flush().is_err());
            }
        }
    }
}
