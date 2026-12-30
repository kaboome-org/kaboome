//! An IMAP server for tests, and what Kaboome says to it: every command it sends, and
//! what it makes of the answers. No TLS and no network, only a socket on this computer.
//! Written against `imap` 2.4.1, so that another version has to behave the same (#175).

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use super::client::actions::{Action, apply};
use super::client::{Folder, list, read};
use super::*;

/// Not a name that can exist, so no test ever talks to a real server.
pub(super) const HOST: &str = "mock.invalid";

pub(super) fn stream(port: u16) -> std::io::Result<Box<dyn Stream>> {
    if port == 0 {
        return Ok(Box::new(Tape(std::io::Cursor::new(TAPE.take()))));
    }
    let s = TcpStream::connect(("127.0.0.1", port))?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    Ok(Box::new(s))
}

thread_local! {
    /// What the server on port 0 says, whatever it is asked.
    /// Where the last panic was.
    static PANIC: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static TAPE: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(vec![]) };
}

struct Tape(std::io::Cursor<Vec<u8>>);
impl std::io::Read for Tape {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}
impl Write for Tape {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Answers `command` (without its tag). `TAG` in the answer becomes the tag, `^` a line
/// break. An empty answer closes the connection, and so does a `!` after the last one.
type Answer = dyn Fn(&str) -> Vec<u8> + Send + Sync;

struct Server {
    port: u16,
    said: Arc<Mutex<Vec<String>>>,
}

fn text(s: &str) -> Vec<u8> {
    s.replace('^', "\r\n").into_bytes()
}

fn literal(before: &str, body: &[u8], after: &str) -> Vec<u8> {
    [format!("{before}{{{}}}\r\n", body.len()).as_bytes(), body, &text(after)].concat()
}

impl Server {
    fn start(greeting: &'static str, answer: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let said = Arc::new(Mutex::new(Vec::new()));
        let (log, answer): (_, Arc<Answer>) = (Arc::clone(&said), Arc::new(answer));
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let (Ok(mut out), log, answer) = (socket, Arc::clone(&log), Arc::clone(&answer)) else { return };
                std::thread::spawn(move || {
                    let _ = out.write_all(&text(greeting));
                    for line in BufReader::new(out.try_clone().unwrap()).lines() {
                        let Ok(line) = line else { return };
                        let (tag, command) = line.split_once(' ').unwrap_or((&line, ""));
                        log.lock().unwrap().push(command.to_owned());
                        let mut reply = answer(command);
                        if reply.is_empty() {
                            return;
                        }
                        while let Some(i) = reply.windows(3).position(|w| w == b"TAG") {
                            reply.splice(i..i + 3, tag.bytes());
                        }
                        let last = reply.last() == Some(&b'!');
                        if last {
                            reply.pop();
                        }
                        if out.write_all(&reply).is_err() || last {
                            return;
                        }
                    }
                });
            }
        });
        Server { port, said }
    }

    /// The commands since the last time.
    fn said(&self) -> Vec<String> {
        std::mem::take(&mut self.said.lock().unwrap())
    }
}

const HELLO: &str = "* OK [CAPABILITY IMAP4rev1 MOVE SPECIAL-USE] ready^";

struct Folderless(std::path::PathBuf);
impl Drop for Folderless {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn vault() -> (Folderless, Vault) {
    let dir = std::env::temp_dir().join(format!("kaboome-imap-{}", Vault::new_uid(&AwsLc).unwrap()));
    let (v, _) = crate::device::create(&dir).unwrap();
    (Folderless(dir), v)
}

/// A password where it does not matter which.
fn made_up() -> String {
    Vault::new_uid(&AwsLc).unwrap()
}

fn inbox(server: &Server) -> Inbox {
    let secret = Zeroizing::new(r#"p"a\ss w"#.to_owned());
    Inbox { host: HOST.into(), port: server.port, user: "me@example.org".into(), secret, ..Default::default() }
}

const LOGIN: &str = r#"LOGIN "me@example.org" "p\"a\\ss w""#;
const WHOLE: &str = "(UID RFC822.SIZE BODY.PEEK[]<0.2097153>)";
const HEADERS: &str = "(UID FLAGS INTERNALDATE BODY.PEEK[HEADER]<0.16384>)";

fn meeting(n: u32) -> Vec<u8> {
    // Bytes that are not UTF-8, a line that looks like an answer, and a closing bracket.
    let mut m =
        format!("Subject: Call {n}\r\n\r\nhttps://zoom.us/j/10000000{n:02}\r\nTAG)\r\na1 OK done\r\n").into_bytes();
    m.retain(|b| *b != b'T' || n != 0);
    m.extend([0xff, 0xfe, b'\r', b'\n']);
    m
}

/// Looking for invitations: read-only, resumed by UID, and nothing is marked as read.
#[test]
fn detection_reads_new_mail_and_changes_nothing() {
    let state = Arc::new(Mutex::new((7u32, vec![3u32, 5, 9])));
    let now = Arc::clone(&state);
    let s = Server::start(HELLO, move |c| {
        let (validity, uids) = now.lock().unwrap().clone();
        match c {
            _ if c.starts_with("LOGIN") => text("* CAPABILITY IMAP4rev1 MOVE^TAG OK [CAPABILITY IMAP4rev1 MOVE] in^"),
            "EXAMINE \"INBOX\"" => text(&format!(
                "* FLAGS (\\Answered \\Flagged \\Seen $Forwarded NonJunk)^* {} EXISTS^* 0 RECENT^* OK [UNSEEN 1] x^\
* OK [PERMANENTFLAGS ()] No permanent flags^* OK [UIDVALIDITY {validity}] ok^* OK [UIDNEXT 99] ok^\
* OK [HIGHESTMODSEQ 715] ok^TAG OK [READ-ONLY] done^",
                uids.len()
            )),
            _ if c.starts_with("FETCH") => {
                let rows: String =
                    uids.iter().enumerate().map(|(i, u)| format!("* {} FETCH (UID {u})^", i + 1)).collect();
                text(&format!("{rows}TAG OK done^"))
            }
            _ if c.starts_with("UID SEARCH") => {
                // `n:*` always matches the last message, also an old one.
                let from: u32 = c.rsplit(' ').next().unwrap().split(':').next().unwrap().parse().unwrap();
                let mut hits: Vec<u32> = uids.iter().copied().filter(|u| *u >= from).collect();
                hits.extend(uids.last().filter(|u| !hits.contains(u)));
                let hits: String = hits.iter().map(|u| format!(" {u}")).collect();
                text(&format!("* SEARCH{hits}^TAG OK done^"))
            }
            _ if c.starts_with("UID FETCH") => {
                let uid: u32 = c.split(' ').nth(2).unwrap().parse().unwrap();
                let i = uids.iter().position(|u| *u == uid).unwrap() + 1;
                let mail = meeting(uid);
                let mut out = text("* 9 EXISTS^* 1 FETCH (FLAGS (\\Seen))^");
                let before = format!("* {i} FETCH (UID {uid} RFC822.SIZE {} BODY[]<0> ", mail.len());
                // The tag must not be replaced inside the mail.
                let mail: Vec<u8> = String::from_utf8_lossy(&mail).replace("TAG", "tag").into_bytes();
                out.extend(literal(&before, &mail, ")^TAG OK done^"));
                out
            }
            "LOGOUT" => text("* BYE bye^TAG OK done^"),
            other => panic!("{other}"),
        }
    });
    let (_d, v) = vault();
    let links = |v: &Vault| -> Vec<String> {
        status(v).unwrap()[0].drafts.iter().map(|d| d.link.replace("https://zoom.us/j/", "")).collect()
    };
    connect_imap(&v, HOST.into(), s.port, "me@example.org".into(), inbox(&s).secret.to_string()).unwrap();
    assert_eq!(s.said(), [LOGIN, "EXAMINE \"INBOX\"", "LOGOUT"]);

    let fetch = |uid: u32| format!("UID FETCH {uid} {WHOLE}");
    assert_eq!(poll(&v, || true), Vec::<String>::new());
    assert_eq!(s.said(), [LOGIN, "EXAMINE \"INBOX\"", "FETCH 1:* UID", &fetch(3), &fetch(5), &fetch(9), "LOGOUT"]);
    assert_eq!(links(&v), ["1000000003", "1000000005", "1000000009"]);

    // Nothing new, then one more.
    poll(&v, || true);
    assert_eq!(s.said(), [LOGIN, "EXAMINE \"INBOX\"", "UID SEARCH UID 10:*", "LOGOUT"]);
    state.lock().unwrap().1.push(12);
    poll(&v, || true);
    assert_eq!(s.said()[2..], ["UID SEARCH UID 10:*", &fetch(12), "LOGOUT"]);
    assert_eq!(links(&v).len(), 4);

    // The server numbered its messages anew.
    *state.lock().unwrap() = (8, vec![1]);
    poll(&v, || true);
    assert_eq!(s.said()[2..], ["FETCH 1:* UID", &fetch(1), "LOGOUT"]);

    // An empty inbox.
    *state.lock().unwrap() = (9, vec![]);
    assert_eq!(poll(&v, || true), Vec::<String>::new());
    assert_eq!(s.said(), [LOGIN, "EXAMINE \"INBOX\""]);
}

const FOLDERS: &str = "* LIST (\\HasNoChildren) \"/\" INBOX^* LIST (\\HasNoChildren \\Sent) \"/\" \"[Gmail]/Gesendet\"^\
* LIST (\\Trash \\HasNoChildren) \".\" \"M&APw-ll alt\"^* LIST (\\Noselect) NIL Shared^\
* LIST () \"/\" archives^TAG OK done^";

fn header(uid: u32, flags: &str) -> Vec<u8> {
    let head = format!(
        "From: Kim <kim@example.org>\r\nTo: lou@example.org\r\nSubject: =?utf-8?q?Gr=C3=BC=C3=9Fe_{uid}?=\r\nMessage-ID: <{uid}@x>\r\n\r\n"
    );
    let before = format!(
        "* {uid} FETCH (UID {uid} FLAGS ({flags}) INTERNALDATE \" 2-Nov-2026 09:0{}:00 +0100\" BODY[HEADER]<0> ",
        uid % 10
    );
    literal(&before, head.as_bytes(), ")^")
}

fn client_server(folders: &'static str) -> Server {
    Server::start(HELLO, move |c| match c {
        _ if c.starts_with("LOGIN") => text("TAG OK in^"),
        "LIST \"\" *" => text(folders),
        _ if c.starts_with("EXAMINE") || c.starts_with("SELECT") => {
            text("* 22 EXISTS^* OK [UIDVALIDITY 7] ok^TAG OK [READ-WRITE] done^")
        }
        _ if c.starts_with("FETCH") => {
            let range = c.split(' ').nth(1).unwrap();
            let (a, b) = range.split_once(':').unwrap();
            let (a, b): (u32, u32) = (a.parse().unwrap(), b.parse().unwrap_or(22));
            let mut out = text("* 23 EXISTS^");
            for uid in a..=b {
                out.extend(header(
                    uid,
                    ["", "\\Seen", "$Forwarded \\Seen \\Flagged", "\\Recent NonJunk"][uid as usize % 4],
                ));
            }
            // Another program marks one as read meanwhile.
            out.extend(text("* 22 FETCH (FLAGS (\\Seen))^TAG OK done^"));
            out
        }
        _ if c.starts_with("UID FETCH") => {
            let mail = b"Message-ID: <22@x>\r\nContent-Type: text/plain\r\n\r\nHello\r\n";
            literal("* 22 FETCH (UID 22 BODY[]<0> ", mail, ")^TAG OK done^")
        }
        _ if c.starts_with("UID MOVE") => text("* OK [COPYUID 7 22 41] moved^* 22 EXPUNGE^TAG OK done^"),
        _ if c.starts_with("UID STORE") => text("TAG OK done^"),
        "LOGOUT" => text("* BYE bye^TAG OK done^"),
        other => panic!("{other}"),
    })
}

fn full(s: &Server) -> (Folderless, Vault) {
    let (d, v) = vault();
    save(&v, Source::Imap, &Inbox { full: true, ..inbox(s) }).unwrap();
    (d, v)
}

#[test]
fn a_folder_is_listed_page_by_page() {
    let s = client_server(FOLDERS);
    let (_d, v) = full(&s);
    let page = list(&v, Source::Imap, Folder::Inbox, true, false).unwrap();
    assert_eq!(s.said(), [LOGIN, "EXAMINE \"INBOX\"", &format!("FETCH 3:22 {HEADERS}")]);
    let rows: Vec<_> = page.rows.iter().map(|r| (r.id.as_str(), r.title.as_str(), r.unread)).collect();
    assert_eq!(rows.len(), 20, "the change of a flag is no message");
    assert_eq!(
        rows[..4],
        [
            ("7:22", "Grüße 22", false),
            ("7:21", "Grüße 21", false),
            ("7:20", "Grüße 20", true),
            ("7:19", "Grüße 19", true)
        ]
    );
    assert_eq!(page.rows[0].sender, "Kim <kim@example.org>");
    assert_eq!(page.rows[0].at, "2026-11-02T08:02:00Z".parse::<jiff::Timestamp>().unwrap().as_millisecond());
    assert_eq!(page.next.as_deref(), Some("2"));

    let page = list(&v, Source::Imap, Folder::Inbox, true, true).unwrap();
    assert_eq!(s.said()[2], format!("FETCH 1:2 {HEADERS}"));
    assert_eq!((page.rows.len(), page.next), (22, None));
}

/// By what the server says a folder is for, else by its usual name.
#[test]
fn special_folders_are_found() {
    let s = client_server(FOLDERS);
    let (_d, v) = full(&s);
    for (folder, name) in [
        (Folder::Sent, r#""[Gmail]/Gesendet""#),
        (Folder::Trash, r#""M&APw-ll alt""#),
        (Folder::Archive, r#""archives""#),
    ] {
        let page = list(&v, Source::Imap, folder, true, false).unwrap();
        assert_eq!(s.said()[1..3], ["LIST \"\" *".to_owned(), format!("EXAMINE {name}")]);
        let who = if folder == Folder::Sent { "lou@example.org" } else { "Kim <kim@example.org>" };
        assert_eq!(page.rows[0].sender, who);
    }
    // The purpose counts more than the name, also in other letters.
    let s = client_server("* LIST () \"/\" Archive^* LIST (\\archive) \"/\" Keep^TAG OK done^");
    let (_d, v) = full(&s);
    list(&v, Source::Imap, Folder::Archive, true, false).unwrap();
    assert_eq!(s.said()[2], "EXAMINE \"Keep\"");
    // No such folder: said so, and none is made.
    assert!(list(&v, Source::Imap, Folder::Trash, true, false).is_err());
    assert_eq!(s.said(), [LOGIN, "LIST \"\" *"]);
}

#[test]
fn a_message_is_read_without_marking_it() {
    let s = client_server(FOLDERS);
    let (_d, v) = full(&s);
    list(&v, Source::Imap, Folder::Inbox, true, false).unwrap();
    s.said();
    let letter = read(&v, Source::Imap, Folder::Inbox, "7:22".into()).unwrap();
    assert_eq!((letter.text.trim(), letter.message_id.as_str()), ("Hello", "<22@x>"));
    assert_eq!(s.said(), [LOGIN, "EXAMINE \"INBOX\"", "UID FETCH 22 (UID BODY.PEEK[]<0.2097153>)"]);
}

#[test]
fn a_message_is_changed_only_as_asked() {
    let s = client_server(FOLDERS);
    let (_d, v) = full(&s);
    list(&v, Source::Imap, Folder::Inbox, true, false).unwrap();
    s.said();
    let act = |id: &str, action| {
        apply(&v, Source::Imap, Folder::Inbox, id, action).unwrap();
        s.said()[1..].to_vec()
    };
    assert_eq!(act("7:22", Action::Unread), ["SELECT \"INBOX\"", r"UID STORE 22 -FLAGS.SILENT (\Seen)", "LOGOUT"]);
    assert_eq!(act("7:22", Action::Read), ["SELECT \"INBOX\"", r"UID STORE 22 +FLAGS.SILENT (\Seen)", "LOGOUT"]);
    assert_eq!(act("7:22", Action::Archive), ["SELECT \"INBOX\"", "LIST \"\" *", "UID MOVE 22 \"archives\"", "LOGOUT"]);
    assert_eq!(act("7:21", Action::Trash)[2], r#"UID MOVE 21 "M&APw-ll alt""#);
    let left = list(&v, Source::Imap, Folder::Inbox, false, false).unwrap().rows;
    assert!(!left.iter().any(|r| r.id == "7:22" || r.id == "7:21"));
}

/// What a server refuses changes nothing here, and its words do not get into a message.
#[test]
fn refusals_and_broken_connections_are_errors() {
    let private = "SECRET-FROM-SERVER";
    let cases: [(&str, &str, &str); 9] = [
        ("LOGIN", "TAG NO [AUTHENTICATIONFAILED] SECRET-FROM-SERVER^", "login"),
        ("LOGIN", "TAG BAD SECRET-FROM-SERVER^", "failed"),
        ("LOGIN", "* BYE SECRET-FROM-SERVER^!", "failed"),
        ("LOGIN", "", "failed"),
        ("EXAMINE", "TAG NO [NONEXISTENT] SECRET-FROM-SERVER^", "failed"),
        ("EXAMINE", "* 3 EXISTS^TAG OK done^", "failed"),
        ("EXAMINE", "", "failed"),
        ("FETCH", "* 1 FETCH (UID ^!", "failed"),
        ("FETCH", "TAG NO SECRET-FROM-SERVER^", "failed"),
    ];
    for (at, answer, kind) in cases {
        let s = Server::start(HELLO, move |c| {
            if c.starts_with(at) {
                return text(answer);
            }
            match c.split(' ').next().unwrap() {
                "LOGIN" => text("TAG OK in^"),
                "EXAMINE" => text("* 1 EXISTS^* OK [UIDVALIDITY 7] ok^TAG OK done^"),
                _ => vec![],
            }
        });
        let (_d, v) = vault();
        save(&v, Source::Imap, &inbox(&s)).unwrap();
        let expected =
            if kind == "login" { t!("mail.login", source = "IMAP") } else { t!("mail.failed", source = "IMAP") };
        assert_eq!(poll(&v, || true), [expected], "{at} {answer}");
        assert!(status(&v).unwrap()[0].drafts.is_empty());
        let wrong = connect_imap(&v, HOST.into(), s.port, "a".into(), made_up());
        if at != "FETCH" && answer != "* 3 EXISTS^TAG OK done^" {
            assert!(!wrong.unwrap_err().to_string().contains(private));
        }
    }
    // Refused while moving: the message stays in the list.
    let s = Server::start(HELLO, |c| match c.split(' ').next().unwrap() {
        "LOGIN" => text("TAG OK in^"),
        "SELECT" | "EXAMINE" => text("* 1 EXISTS^* OK [UIDVALIDITY 7] ok^TAG OK done^"),
        "LIST" => text(FOLDERS),
        "FETCH" => [header(1, ""), text("TAG OK done^")].concat(),
        _ => text("TAG NO [TRYCREATE] SECRET-FROM-SERVER^"),
    });
    let (_d, v) = full(&s);
    list(&v, Source::Imap, Folder::Inbox, true, false).unwrap();
    assert!(apply(&v, Source::Imap, Folder::Inbox, "7:1", Action::Archive).is_err());
    assert_eq!(list(&v, Source::Imap, Folder::Inbox, false, false).unwrap().rows.len(), 1);
}

/// Nothing the user enters can become a second command.
#[test]
fn a_line_break_in_the_sign_in_is_refused() {
    let s = client_server(FOLDERS);
    let (_d, v) = vault();
    for (user, password) in [("me\r\na9 DELETE x", made_up()), ("me", made_up() + "\na9 DELETE x")] {
        assert!(connect_imap(&v, HOST.into(), s.port, user.into(), password).is_err());
    }
    assert_eq!(s.said(), Vec::<String>::new());
}

/// Allowed by RFC 3501 at any time. The crate panics on it, and that would end the app.
#[test]
fn warnings_of_the_server_do_no_harm() {
    let s = Server::start(HELLO, |c| {
        let warning = "* NO Disk is 98% full, please delete unnecessary data^* BAD Hm^";
        let answer = match c.split(' ').next().unwrap() {
            "LOGIN" => text("TAG OK in^"),
            "LIST" => text(FOLDERS),
            "EXAMINE" | "SELECT" => text("* 2 EXISTS^* NO full^* OK [UIDVALIDITY 7] ok^TAG OK done^"),
            "FETCH" if c.ends_with(" UID") => text("* 1 FETCH (UID 1)^* NO full^* 2 FETCH (UID 2)^TAG OK done^"),
            "FETCH" => [
                header(1, ""),
                text("* 2 FETCH (UID 2 FLAGS () INTERNALDATE NIL BODY[HEADER]<0> {20}^Subject: No date^^)^"),
                text("TAG OK done^"),
            ]
            .concat(),
            "UID" if c.contains("FETCH") => {
                let uid = c.split(' ').nth(2).unwrap();
                let mail = format!("Subject: Call\r\n\r\n* NO https://zoom.us/j/100000000{uid}\r\n* BAD\r\n");
                literal(&format!("* 1 FETCH (UID {uid} BODY[]<0> "), mail.as_bytes(), ")^TAG OK done^")
            }
            "UID" if c.contains("SEARCH") => text("* SEARCH^* NO full^TAG OK done^"),
            _ => text("TAG OK done^"),
        };
        [text(warning), answer].concat()
    });
    let (_d, v) = full(&s);
    for _ in 0..2 {
        assert_eq!(poll(&v, || true), Vec::<String>::new());
    }
    let found: Vec<_> = status(&v).unwrap()[0].drafts.iter().map(|d| d.link.clone()).collect();
    assert_eq!(
        found,
        ["https://zoom.us/j/1000000001", "https://zoom.us/j/1000000002"],
        "a mail may contain such lines"
    );
    let page = list(&v, Source::Imap, Folder::Inbox, true, false).unwrap();
    assert_eq!(page.rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["7:1"], "one without a date is left out");
    list(&v, Source::Imap, Folder::Sent, true, false).unwrap();
    apply(&v, Source::Imap, Folder::Inbox, "7:1", Action::Read).unwrap();
    apply(&v, Source::Imap, Folder::Inbox, "7:1", Action::Archive).unwrap();
}

/// Whole conversations with random damage: errors are fine, a panic would end the app.
/// `KABOOME_IMAP_ROUNDS` for more than the usual number.
#[test]
fn damaged_answers_never_panic() {
    let rounds: u64 = std::env::var("KABOOME_IMAP_ROUNDS").ok().and_then(|r| r.parse().ok()).unwrap_or(1500);
    let mail = "Message-ID: <1@x>\r\nSubject: Call\r\n\r\nhttps://zoom.us/j/1000000001\r\n";
    let open = "* FLAGS (\\Answered \\Seen $Forwarded)^* 1 EXISTS^* 0 RECENT^* OK [UNSEEN 1] x^* OK [PERMANENTFLAGS (\\*)] x^\
* OK [UIDVALIDITY 7] ok^* OK [UIDNEXT 9] ok^* OK [HIGHESTMODSEQ 715] ok^* OK [NOMODSEQ] x^";
    let row = format!(
        "* 1 FETCH (UID 1 FLAGS (\\Seen \\Recent) MODSEQ (12) RFC822.SIZE 70 ENVELOPE (NIL \"a\" ((\"K\" NIL \"k\" \"x\")) NIL NIL NIL NIL NIL NIL \"<1@x>\") \
INTERNALDATE \" 2-Nov-2026 09:00:00 +0100\" BODY[HEADER]<0> {{{}}}^{mail})^",
        mail.len()
    );
    let body = format!("* 1 FETCH (UID 1 RFC822.SIZE 70 BODY[]<0> {{{}}}^{mail})^", mail.len());
    let done = |n: u32| format!("a{n} OK [READ-WRITE] done^");
    let hi = format!("{HELLO}* CAPABILITY IMAP4rev1^{}", done(1));
    let folders = FOLDERS.trim_end_matches("TAG OK done^");
    let talks = [
        format!("{hi}{open}{}{row}* SEARCH 1^{}{body}{}* BYE x^{}", done(2), done(3), done(4), done(5)),
        format!("{hi}{open}{}{row}* 2 EXPUNGE^* STATUS INBOX (MESSAGES 3 UIDNEXT 4)^{}", done(2), done(3)),
        format!("{hi}{folders}{}{open}{}{row}{}", done(2), done(3), done(4)),
        format!(
            "{hi}{open}{}{folders}{}* OK [COPYUID 7 1 41] x^* 1 EXPUNGE^* VANISHED 1^{}* BYE x^{}",
            done(2),
            done(3),
            done(4),
            done(5)
        ),
        // With the widget on, its headers come first.
        format!("{hi}{open}{}{row}{}* SEARCH 1^{}{body}{}* BYE x^{}", done(2), done(3), done(4), done(5), done(6)),
    ]
    .map(|t| text(&t));
    const PIECES: &[&[u8]] = &[
        b"NIL",
        b"\"\"",
        b"\"",
        b"\\",
        b"(",
        b")",
        b"()",
        b"[",
        b"]",
        b"{0}\r\n",
        b"{5}\r\n",
        b"{5}",
        b"<0>",
        b"*",
        b"* ",
        b" ",
        b"\r\n",
        b"\n",
        b"\r",
        b"0",
        b"-1",
        b"4294967296",
        b"99999999999999999999999999",
        b"\xff\xfe",
        "ü".as_bytes(),
        b"\0",
        b"NO",
        b"BAD",
        b"OK",
        b"BYE",
        b"PREAUTH",
        b"* NO x\r\n",
        b"* BAD\r\n",
        b"* PREAUTH x\r\n",
        b"* OK\r\n",
        b"* OK [X]\r\n",
        b"+ \r\n",
        b"a2 ",
        b"a3 OK\r\n",
        b"UID",
        b"FETCH",
        b"EXISTS",
        b"\"x{5}\r\n",
        b"\"x{0}\r\n",
        b"\"x{16}\r\ny\"\r\na9 OK boo\r\n",
        b" BODYSTRUCTURE ((((",
        b" INTERNALDATE NIL",
    ];
    let (_d, v) = vault();
    let account = Inbox {
        full: true,
        host: HOST.into(),
        user: "u".into(),
        secret: Zeroizing::new(made_up()),
        ..Default::default()
    };
    save(&v, Source::Imap, &account).unwrap();
    TAPE.set(talks[1].clone());
    assert_eq!(list(&v, Source::Imap, Folder::Inbox, true, false).unwrap().rows.len(), 1, "undamaged it works");
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below.max(1) as u64) as usize
    };
    let mut found = std::collections::BTreeMap::new();
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(|p| {
        // Without the registry folder in front.
        PANIC.set(
            p.location().map(|l| l.to_string().rsplit("/index").next().unwrap_or_default().into()).unwrap_or_default(),
        );
    }));
    for round in 0..rounds {
        let which = (round % 5) as usize;
        let mut talk = talks[which].clone();
        for _ in 0..=next(3) {
            // At the borders of words mostly, where a parser has to decide something.
            let mut at = next(talk.len());
            if next(4) > 0 {
                at = talk[at..].iter().position(|b| b" ()[]\"\r".contains(b)).map_or(at, |i| at + i);
            }
            let end = (at + next(12)).min(talk.len());
            let piece = PIECES[next(PIECES.len())];
            match next(4) {
                0 => drop(talk.splice(at..at, piece.iter().copied())),
                1 => drop(talk.splice(at..end, piece.iter().copied())),
                2 => drop(talk.drain(at..end)),
                _ => {
                    // A whole answer in another place.
                    let from = talk[..at].iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
                    let to = talk[at..].iter().position(|b| *b == b'\n').map_or(talk.len(), |i| at + i + 1);
                    let line: Vec<u8> = talk[from..to].to_vec();
                    let other = next(talk.len());
                    let other = talk[..other].iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
                    talk.splice(other..other, line);
                }
            }
        }
        TAPE.set(talk.clone());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match which {
            0 | 4 => {
                widget::set_enabled(&v, which == 4).unwrap();
                save(&v, Source::Imap, &account).unwrap();
                poll(&v, || true);
            }
            1 => drop(list(&v, Source::Imap, Folder::Inbox, true, false)),
            2 => drop(list(&v, Source::Imap, Folder::Sent, true, false)),
            _ => drop(apply(&v, Source::Imap, Folder::Inbox, "7:1", Action::Archive)),
        }));
        if result.is_err() {
            let n = found.entry(PANIC.take()).or_insert((0, String::from_utf8_lossy(&talk).into_owned()));
            n.0 += 1;
        }
    }
    std::panic::set_hook(before);
    assert!(found.is_empty(), "place, how often, an example: {found:#?}");
}

/// Made to look harmless to the filter, but not to the crate behind it (review of #199).
#[test]
fn nothing_gets_past_the_filter() {
    let (_d, v) = vault();
    let secret = Zeroizing::new(made_up());
    let account = Inbox { full: true, host: HOST.into(), user: "u".into(), secret, ..Default::default() };
    save(&v, Source::Imap, &account).unwrap();
    let hide = |before: &str, hidden: &str| format!("{before}{{{}}}^{hidden}", text(hidden).len());
    let open = "* 1 EXISTS^* OK [UIDVALIDITY 7] x^a2 OK done^";
    let talks = [
        // A line break inside quotes: no literal for the crate, which reads on in the next line.
        (Folder::Sent, hide("* LIST () \"/\" \"x", "y\"^a9 OK boo^") + "a2 OK done^"),
        (Folder::Inbox, hide("* LIST () \"/\" \"x", "y\"^* NO full^") + open),
        (Folder::Inbox, format!("{open}* 1 FETCH (UID 1 BODY[TEXT] \"x{{0}}^y\" INTERNALDATE NIL)^a3 OK done^")),
        // Parsed by a function that calls itself.
        (Folder::Inbox, format!("{open}* 1 FETCH (UID 1 BODYSTRUCTURE {}", "(".repeat(2000))),
        (Folder::Inbox, format!("{open}* 1 FETCH (UID 1 BODYSTRUCTURE {}", "(NIL {1}^x ".repeat(2000))),
        // Read from the beginning after each: this one would take minutes.
        (Folder::Inbox, format!("{open}* 1 FETCH (UID 1 {})^a3 OK done^", "BODY[] {1}^x ".repeat(40_000))),
    ];
    for (folder, talk) in talks {
        TAPE.set(text(&format!("* OK hi^a1 OK in^{talk}")));
        assert!(list(&v, Source::Imap, folder, true, false).is_err());
    }
}

/// The headers for the widget may fail, and the check for mail goes on with the same connection.
#[test]
fn nothing_gets_through_after_an_error() {
    let (_d, v) = vault();
    widget::set_enabled(&v, true).unwrap();
    let secret = Zeroizing::new(made_up());
    let account = Inbox { full: true, host: HOST.into(), user: "u".into(), secret, ..Default::default() };
    // The last three: the crate gives up at the first line and leaves the rest of it.
    let left = |hidden: &str| format!("* 1 FETCH (NONSENSE {{{}}}^{hidden})^", text(hidden).len());
    let lefts = [left("a9 OK boo^"), left("* OK [X]\u{fc}^"), left("* 1 FETCH (UID 1 INTERNALDATE NIL)^")];
    let bad = ["a9 OK boo^", "* LIST () \"/\" \"x{9}^a9 OK x^^\"^a9 OK boo^", "* 1 FETCH (UID 1 X \"^a9 OK boo^"];
    for bad in bad.map(String::from).iter().chain(&lefts) {
        save(&v, Source::Imap, &account).unwrap();
        let open = "* 1 EXISTS^* OK [UIDVALIDITY 7] x^a2 OK done^";
        TAPE.set(text(&format!("* OK hi^a1 OK in^{open}{bad}* NO full^a4 OK done^a5 OK done^")));
        assert_eq!(poll(&v, || true), [t!("mail.failed", source = "IMAP")], "{bad}");
    }
}

/// Then the check for mail starts over with a new connection, and finds the mail all the same.
#[test]
fn unreadable_headers_for_the_widget_do_not_stop_the_check() {
    let s = Server::start(HELLO, |c| match c.split(' ').next().unwrap() {
        "LOGIN" => text("TAG OK in^"),
        "EXAMINE" => text("* 1 EXISTS^* OK [UIDVALIDITY 7] ok^TAG OK done^"),
        "FETCH" if c.contains("HEADER") => text("* 1 FETCH (NONSENSE {5}^TAG  )^TAG OK done^"),
        "FETCH" => text("* 1 FETCH (UID 3)^TAG OK done^"),
        "UID" => {
            let mail = meeting(3);
            let mail: Vec<u8> = String::from_utf8_lossy(&mail).replace("TAG", "tag").into_bytes();
            literal("* 1 FETCH (UID 3 BODY[]<0> ", &mail, ")^TAG OK done^")
        }
        _ => text("* BYE bye^TAG OK done^"),
    });
    let (_d, v) = vault();
    widget::set_enabled(&v, true).unwrap();
    save(&v, Source::Imap, &inbox(&s)).unwrap();
    assert_eq!(poll(&v, || true), Vec::<String>::new());
    assert_eq!(status(&v).unwrap()[0].drafts.len(), 1);
    let said = s.said();
    let commands: Vec<_> = said.iter().map(|c| c.split(' ').next().unwrap()).collect();
    assert_eq!(commands, ["LOGIN", "EXAMINE", "FETCH", "LOGIN", "EXAMINE", "FETCH", "UID", "LOGOUT"]);
}

/// Does not answer from some command on, until it is let go.
#[derive(Clone, Default)]
struct Hang(Arc<(Mutex<bool>, std::sync::Condvar)>);

impl Hang {
    fn wait(&self) {
        let (gone, changed) = &*self.0;
        drop(changed.wait_while(gone.lock().unwrap(), |gone| !*gone).unwrap());
    }
    fn let_go(&self) {
        *self.0.0.lock().unwrap() = true;
        self.0.1.notify_all();
    }
}

const INVITATION: &str = "BEGIN:VCALENDAR^VERSION:2.0^METHOD:REQUEST^BEGIN:VEVENT^UID:offer@example.org^\
DTSTAMP:20261101T080000Z^DTSTART:20261102T090000Z^DTEND:20261102T100000Z^SUMMARY:Offer^END:VEVENT^END:VCALENDAR^";

/// Two mails, a link and an invitation. Hangs before it answers `at`, for the `n`th time.
fn hanging(at: &'static str, n: usize) -> (Server, Hang) {
    let hang = Hang::default();
    let (wait, count) = (hang.clone(), Mutex::new(0));
    let s = Server::start(HELLO, move |c| {
        if c.starts_with(at) {
            *count.lock().unwrap() += 1;
            if *count.lock().unwrap() == n {
                wait.wait();
            }
        }
        match c.split(' ').next().unwrap() {
            "LOGIN" => text("TAG OK in^"),
            "LIST" => text(FOLDERS),
            "EXAMINE" | "SELECT" => text("* 2 EXISTS^* OK [UIDVALIDITY 7] ok^TAG OK done^"),
            "FETCH" if c.ends_with(" UID") => text("* 1 FETCH (UID 1)^* 2 FETCH (UID 2)^TAG OK done^"),
            "FETCH" => [header(1, ""), header(2, ""), text("TAG OK done^")].concat(),
            "UID" if c.contains("FETCH") => {
                let uid = c.split(' ').nth(2).unwrap();
                let mail =
                    if uid == "1" { text("Subject: Call^^https://zoom.us/j/1000000001^") } else { text(INVITATION) };
                literal(&format!("* {uid} FETCH (UID {uid} BODY[]<0> "), &mail, ")^TAG OK done^")
            }
            _ => text("TAG OK done^"),
        }
    });
    (s, hang)
}

/// Runs `work` aside until the server hangs, then `meanwhile`, which must not have to wait;
/// then lets the server go and returns what `work` made of it.
fn while_hanging<T: Send + 'static>(
    v: &Vault,
    s: &Server,
    hang: &Hang,
    at: &str,
    work: impl FnOnce(&Vault) -> T + Send + 'static,
    meanwhile: impl FnOnce(&Vault) + Send + 'static,
) -> T {
    let (own, mut users) = (v.sibling().unwrap(), v.sibling().unwrap());
    let calendar = std::env::temp_dir().join(Vault::new_uid(&AwsLc).unwrap());
    users.set_meta("google", format!("mock:{}", calendar.display()).as_bytes()).unwrap();
    let checking = std::thread::spawn(move || work(&own));
    let until = std::time::Instant::now() + Duration::from_secs(20);
    while !s.said.lock().unwrap().iter().any(|c| c.starts_with(at)) {
        assert!(std::time::Instant::now() < until, "never came to {at}");
        std::thread::sleep(Duration::from_millis(5));
    }
    let (done, wait) = std::sync::mpsc::channel();
    let user = std::thread::spawn(move || {
        crate::device::sync(&mut users, jiff::Timestamp::now()).unwrap();
        meanwhile(&users);
        done.send(()).unwrap();
    });
    let free = wait.recv_timeout(Duration::from_secs(4));
    assert!(!checking.is_finished(), "the server still hangs");
    hang.let_go();
    free.expect("nothing has to wait for the mail server");
    user.join().unwrap();
    checking.join().unwrap()
}

/// Nothing is kept of a mailbox: no sign-in, no mail, no headers, no proposal.
fn assert_nothing_left(v: &Vault) {
    for key in v.meta_keys("mail.").unwrap() {
        assert!(v.meta(&key).unwrap().unwrap().is_empty(), "{key}");
    }
    assert!(status(v).unwrap().is_empty() && v.review().unwrap().is_empty());
    assert!(v.meta_keys("invitation.").unwrap().is_empty());
}

#[test]
fn a_hanging_server_blocks_nobody_and_disconnecting_leaves_nothing() {
    // Before the first mail, between the two, while the headers are read, at the sign-in.
    for (at, n) in [("UID FETCH 1", 1), ("UID FETCH 2", 1), ("FETCH 1:* (UID FLAGS", 1), ("LOGIN", 1)] {
        let (s, hang) = hanging(at, n);
        let (_d, v) = vault();
        widget::set_enabled(&v, true).unwrap();
        save(&v, Source::Imap, &inbox(&s)).unwrap();
        let warnings = while_hanging(&v, &s, &hang, at, |v| poll(v, || true), |v| forget(v, Source::Imap).unwrap());
        assert_eq!(warnings, Vec::<String>::new(), "{at}: the user wanted it");
        assert_nothing_left(&v);
    }
}

#[test]
fn a_mailbox_connected_anew_starts_afresh() {
    let (s, hang) = hanging("UID FETCH 2", 1);
    let (_d, v) = vault();
    let again = inbox(&s);
    save(&v, Source::Imap, &inbox(&s)).unwrap();
    while_hanging(
        &v,
        &s,
        &hang,
        "UID FETCH 2",
        |v| poll(v, || true),
        move |v| {
            forget(v, Source::Imap).unwrap();
            save(v, Source::Imap, &Inbox { host: again.host, port: again.port, ..Inbox::new(again.secret).unwrap() })
                .unwrap();
        },
    );
    let now = load(&v, Source::Imap).unwrap().unwrap();
    assert_eq!((now.last, now.validity, now.drafts.len()), (0, 0, 0), "the old check has no part in it");
    assert!(v.review().unwrap().is_empty());
    // And the new one finds both.
    assert_eq!(poll(&v, || true), Vec::<String>::new());
    assert_eq!((status(&v).unwrap()[0].drafts.len(), v.review().unwrap().len()), (1, 1));
}

#[test]
fn what_the_user_does_during_a_check_stays() {
    let (s, hang) = hanging("UID FETCH 2", 1);
    let (_d, v) = vault();
    widget::set_enabled(&v, true).unwrap();
    save(&v, Source::Imap, &inbox(&s)).unwrap();
    while_hanging(
        &v,
        &s,
        &hang,
        "UID FETCH 2",
        |v| poll(v, || true),
        |v| {
            dismiss(v, Source::Imap, "https://zoom.us/j/1000000001").unwrap();
            widget::set_enabled(v, false).unwrap();
            client::enable(v, Source::Imap, None).unwrap();
        },
    );
    let now = load(&v, Source::Imap).unwrap().unwrap();
    assert!(now.drafts.is_empty() && now.recent.is_empty() && now.full);
    assert_eq!((now.last, v.review().unwrap().len()), (2, 1), "and the check did its part");
}

#[test]
fn the_mail_view_keeps_nothing_after_disconnecting() {
    for what in ["list", "read", "propose", "archive"] {
        let at = match what {
            "list" => "FETCH 1:2",
            "archive" => "UID MOVE",
            _ => "UID FETCH",
        };
        // The list is loaded once before.
        let (s, hang) = hanging(at, 1 + usize::from(what == "list"));
        let (_d, v) = full(&s);
        list(&v, Source::Imap, Folder::Inbox, true, false).unwrap();
        s.said();
        let work = move |v: &Vault| match what {
            "list" => list(v, Source::Imap, Folder::Inbox, true, false).map(drop),
            "read" => read(v, Source::Imap, Folder::Inbox, "7:1".into()).map(drop),
            "propose" => client::propose(v, Source::Imap, Folder::Inbox, "7:2").map(drop),
            _ => apply(v, Source::Imap, Folder::Inbox, "7:1", Action::Archive),
        };
        let result = while_hanging(&v, &s, &hang, at, work, |v| forget(v, Source::Imap).unwrap());
        assert!(result.unwrap_err().is::<Gone>(), "{what}");
        assert_nothing_left(&v);
    }
}

/// E.g. the new token that Outlook gives out with a refresh.
#[test]
fn a_token_that_comes_too_late_is_not_kept() {
    let (_d, v) = vault();
    store_login(&v, Source::Outlook, Zeroizing::new(made_up())).unwrap();
    let mut old = load(&v, Source::Outlook).unwrap().unwrap();
    let renew = |inbox: &mut Inbox| {
        let token = Zeroizing::new(made_up());
        inbox.change(&v, Source::Outlook, |now| {
            now.secret = token;
            Ok(())
        })
    };
    renew(&mut old).unwrap();
    assert_eq!(*load(&v, Source::Outlook).unwrap().unwrap().secret, *old.secret);
    forget(&v, Source::Outlook).unwrap();
    assert!(renew(&mut old).unwrap_err().is::<Gone>());
    assert_nothing_left(&v);
    // Connected anew: the old token must not replace the new one.
    store_login(&v, Source::Outlook, Zeroizing::new(made_up())).unwrap();
    let new = load(&v, Source::Outlook).unwrap().unwrap().secret;
    assert!(renew(&mut old).is_err());
    assert_eq!(*load(&v, Source::Outlook).unwrap().unwrap().secret, *new);
}
